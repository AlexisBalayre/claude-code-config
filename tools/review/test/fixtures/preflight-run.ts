import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

// The machine's own git config (signing, hooks) stays out of the fixture.
const GIT_ENV = {
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_AUTHOR_NAME: "t",
  GIT_AUTHOR_EMAIL: "t@example.com",
  GIT_COMMITTER_NAME: "t",
  GIT_COMMITTER_EMAIL: "t@example.com",
};

export interface Run {
  trigger?: string;
  /** Files the default branch holds beside `src/a.ts`. */
  main?: Record<string, string>;
  /** Files of the PR's base, when it is not the default branch. */
  base?: Record<string, string>;
  change?: (git: (...args: string[]) => void, write: (files: Record<string, string>) => void, work: string) => void;
  /** A record of an earlier round of the PR: one that errored, one that completed, or one of the head itself. */
  reviewed?: "errored" | "completed" | "head";
  headState?: string;
  /** The PR the head's status was posted for; null for a status whose link names none. */
  headPr?: number | null;
  /** What gh answers for the head's status, in place of the one built from `headState`. */
  statusBody?: string;
  /** Origin has no `ci/review-metrics` yet. */
  noMetrics?: boolean;
  /**
   * A second push after `change`, whose old head has a success verdict and a
   * round: one that only rebases, one that only rewrites the line of that
   * round's nit, or one more commit.
   */
  push?: "rebase" | "minor" | "commit";
  /** The base every stored round was reviewed against, when not the PR's own; null for a record that names none. */
  recordBase?: string | null;
  /** The old head's verdict was itself kept from an earlier head, which holds the round. */
  chained?: boolean;
  /** A newer round, of another head, against the PR's own base. */
  newerRound?: boolean;
  /** `ci/review-metrics` holds no round of the PR, whatever `push` would store. */
  noRounds?: boolean;
  /** What the second read of the PR's base answers: a retarget during the run. */
  movedTo?: string;
  env?: Record<string, string>;
}

/** What the preflight does with PR 1: whether it skips, and the statuses it posts. */
export function preflight({ trigger = "opened", main = {}, base, change, reviewed, headState, headPr = 1, statusBody, noMetrics, push, recordBase, chained, newerRound, noRounds, movedTo, env }: Run) {
  const dir = mkdtempSync(join(tmpdir(), "preflight-"));
  const work = join(dir, "work");
  const git = (...args: string[]) => {
    execFileSync("git", args, { cwd: work, env: { ...process.env, ...GIT_ENV } });
  };
  const revParse = () => execFileSync("git", ["rev-parse", "HEAD"], { cwd: work, encoding: "utf8" }).trim();
  const write = (files: Record<string, string>) => {
    for (const [path, text] of Object.entries(files)) {
      mkdirSync(dirname(join(work, path)), { recursive: true });
      writeFileSync(join(work, path), text);
    }
  };
  const commit = () => {
    git("add", "-A");
    git("commit", "-q", "--allow-empty", "-m", "c");
  };
  const baseRef = base ? "stack" : "main";
  const rounds: Record<string, unknown>[] = [];
  const addRound = (round: Record<string, unknown>) => {
    const base_ref = recordBase === undefined ? baseRef : (recordBase ?? undefined);
    rounds.push({ pr_number: 1, timestamp: "1", base_ref, ...round });
  };
  const storeRounds = () => {
    if (noRounds || rounds.length === 0) return;
    git("checkout", "-q", "--orphan", "metrics");
    git("rm", "-rqf", ".");
    write(Object.fromEntries(rounds.map((round, i) => [`records/${i + 1}.json`, JSON.stringify(round, null, 2)])));
    commit();
    git("push", "-q", "-f", "origin", "metrics:ci/review-metrics");
    git("checkout", "-q", "pr");
  };
  const init = (...args: string[]) => {
    execFileSync("git", ["init", "-q", "-b", "main", ...args], { env: { ...process.env, ...GIT_ENV } });
  };
  init("--bare", join(dir, "origin.git"));
  init(work);
  git("remote", "add", "origin", join(dir, "origin.git"));
  write({ "src/a.ts": "a\n", ".claude/skills/s.md": "s\n", ...main });
  commit();
  git("push", "-q", "origin", "main", ...(noMetrics ? [] : ["main:ci/review-metrics"]));
  if (reviewed && reviewed !== "head") addRound({ commit_sha: "0".repeat(40), is_error: reviewed === "errored" });
  if (base) {
    git("checkout", "-q", "-b", "stack");
    write(base);
    commit();
    git("push", "-q", "origin", "stack");
  }
  git("checkout", "-q", "-b", "pr");
  change ? change(git, write, work) : write({ "src/a.ts": "a\nb\nc\n" });
  commit();
  let before = "";
  if (push) {
    before = revParse();
    git("push", "-q", "origin", "pr");
  }
  if (push === "rebase") {
    git("checkout", "-q", "main");
    write({ "other.txt": "moved\n" });
    commit();
    git("push", "-q", "origin", "main");
    git("checkout", "-q", "pr");
    git("rebase", "-q", "main");
  }
  const keptFrom = "c".repeat(40);
  if (push) {
    const findings = push === "minor" ? [{ tag: "nit", file: "src/a.ts", line: "2" }] : [];
    addRound({ commit_sha: chained ? keptFrom : before, is_error: false, findings, prior_importants: [] });
  }
  if (push === "minor" || push === "commit") {
    write({ "src/a.ts": "a\nB\nc\n" });
    commit();
  }
  const head = revParse();
  // Later than the old head's round: a tie would leave that one the newest.
  if (reviewed === "head") addRound({ commit_sha: head, is_error: false, timestamp: "2" });
  if (newerRound) addRound({ commit_sha: "d".repeat(40), is_error: false, timestamp: "3", base_ref: baseRef });
  storeRounds();
  git("fetch", "-q", "origin");
  const log = join(dir, "gh.log");
  const verdict = { context: "claude-review", state: "success", description: "no blocking issues", target_url: "u?pr=1" };
  const beforeVerdict = chained ? { ...verdict, description: `Verdict kept from ${keptFrom}; no blocking issues` } : verdict;
  const headLink = headPr === null ? "u" : `u?pr=${headPr}`;
  const headStatus = { statuses: headState ? [{ ...verdict, state: headState, target_url: headLink }] : [] };
  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh
echo "$*" >> "${log}"
case "$*" in
  *headRefOid*) echo '{"headRefOid":"${head}"}' ;;
  *baseRefName*)
    if [ -f "${dir}/base-read" ]; then echo '{"baseRefName":"${movedTo ?? baseRef}"}'
    else touch "${dir}/base-read"; echo '{"baseRefName":"${baseRef}"}'; fi ;;
  *commits/${before || "none"}/status"?per_page=100") echo '${JSON.stringify({ statuses: [beforeVerdict] })}' ;;
  # One full page: the default 30 statuses could leave claude-review out.
  *commits/${head}/status"?per_page=100") echo '${statusBody ?? JSON.stringify(headStatus)}' ;;
esac
`,
  );
  chmodSync(join(dir, "gh"), 0o755);
  writeFileSync(join(dir, "output"), "");
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src/review-preflight.script.ts")], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    timeout: 60_000,
    env: {
      ...process.env,
      ...GIT_ENV,
      PATH: `${dir}:${process.env.PATH ?? ""}`,
      GITHUB_WORKSPACE: work,
      GITHUB_REPOSITORY: "o/r",
      GITHUB_RUN_ID: "1",
      GITHUB_OUTPUT: join(dir, "output"),
      GITHUB_WORKFLOW_REF: "",
      REVIEW_DEFAULT_BRANCH: "main",
      REVIEW_PR_NUMBER: "1",
      REVIEW_TRIGGER: trigger,
      REVIEW_COMMENT: "",
      REVIEW_BEFORE_SHA: before,
      REVIEW_AFTER_SHA: before && head,
      ...env,
    },
  });
  const output = readFileSync(join(dir, "output"), "utf8");
  return {
    skip: output.includes("skip=true"),
    reviews: output.includes("mode_line=Mode: full"),
    posts: readFileSync(log, "utf8")
      .split("\n")
      .filter((call) => call.includes("--method POST")),
  };
}
