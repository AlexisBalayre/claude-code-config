import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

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

const KEY = { ".claude/project.env": 'REVIEW_SMALL_PR_LINES="10"\n' };

interface Run {
  trigger?: string;
  /** Files the default branch holds beside `src/a.ts`. */
  main?: Record<string, string>;
  /** Files of the PR's base, when it is not the default branch. */
  base?: Record<string, string>;
  change?: (git: (...args: string[]) => void, write: (files: Record<string, string>) => void) => void;
  /** A record of an earlier round of the PR. */
  reviewed?: boolean;
  headState?: string;
}

/** What the preflight does with PR 1: whether it skips, and the statuses it posts. */
function preflight({ trigger = "opened", main = KEY, base, change, reviewed, headState }: Run) {
  const dir = mkdtempSync(join(tmpdir(), "small-pr-"));
  const work = join(dir, "work");
  const git = (...args: string[]) => {
    execFileSync("git", args, { cwd: work, env: { ...process.env, ...GIT_ENV } });
  };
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
  execFileSync("git", ["init", "-q", "--bare", "-b", "main", join(dir, "origin.git")]);
  execFileSync("git", ["init", "-q", "-b", "main", work]);
  git("remote", "add", "origin", join(dir, "origin.git"));
  write({ "src/a.ts": "a\n", ".claude/skills/s.md": "s\n", ...main });
  commit();
  git("push", "-q", "origin", "main", "main:ci/review-metrics");
  if (reviewed) {
    git("checkout", "-q", "--orphan", "metrics");
    git("rm", "-rqf", ".");
    const record = { pr_number: 1, commit_sha: "0".repeat(40), timestamp: "1", is_error: true };
    write({ "records/1.json": JSON.stringify(record, null, 2) });
    commit();
    git("push", "-q", "-f", "origin", "metrics:ci/review-metrics");
    git("checkout", "-q", "main");
  }
  const baseRef = base ? "stack" : "main";
  if (base) {
    git("checkout", "-q", "-b", "stack");
    write(base);
    commit();
    git("push", "-q", "origin", "stack");
  }
  git("checkout", "-q", "-b", "pr");
  change ? change(git, write) : write({ "src/a.ts": "a\nb\nc\n" });
  commit();
  git("fetch", "-q", "origin");
  const head = execFileSync("git", ["rev-parse", "HEAD"], { cwd: work, encoding: "utf8" }).trim();
  const log = join(dir, "gh.log");
  const status = headState ? `${headState}\\tno blocking issues` : "";
  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh
echo "$*" >> "${log}"
case "$*" in
  *headRefOid*) echo '{"headRefOid":"${head}"}' ;;
  *baseRefName*) echo '{"baseRefName":"${baseRef}"}' ;;
  *--jq*) printf '${status}\\n' ;;
esac
`,
  );
  chmodSync(join(dir, "gh"), 0o755);
  writeFileSync(join(dir, "output"), "");
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src/review-preflight.script.ts")], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    timeout: 10_000,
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
      REVIEW_BEFORE_SHA: "",
      REVIEW_AFTER_SHA: "",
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

const REVIEWED = { skip: false, reviews: true, posts: [] };

describe("a PR under REVIEW_SMALL_PR_LINES", () => {
  it("gets a pending status that says so, and no model review", () => {
    const run = preflight({});
    expect(run.skip).toBe(true);
    expect(run.posts).toHaveLength(1);
    expect(run.posts[0]).toContain("state=pending");
    expect(run.posts[0]).toContain("description=Not reviewed (small): 2 changed lines ");
  });

  it.each([
    ["no profile", { main: {} }],
    ["the key unset", { main: { ".claude/project.env": "GIT_TRUNK=main\n" } }],
    ["the key 0", { main: { ".claude/project.env": "REVIEW_SMALL_PR_LINES=0\n" } }],
    ["the key only on a base that is not the default branch", { main: {}, base: KEY }],
    ["as many lines as the key", { main: { ".claude/project.env": "REVIEW_SMALL_PR_LINES=2\n" } }],
    ["a request by comment", { trigger: "comment" }],
    ["an earlier round", { reviewed: true }],
    ["a verdict already on the head", { headState: "success" }],
    [
      "generated paths only the base names",
      {
        base: { ".claude/project.env": "GENERATED_PATHS_REGEX='.'\n" },
        change: (_git, write) => write({ "src/a.ts": "a\n".repeat(20) }),
      },
    ],
  ] satisfies [string, Run][])("is reviewed with %s", (_label, run) => {
    expect(preflight(run)).toEqual(REVIEWED);
  });

  it.each([".github/x.yml", ".claude/x.md", "tools/hooks-rs/src/x.rs", "setup.sh"])(
    "is reviewed when it touches %s",
    (path) => {
      expect(preflight({ change: (_git, write) => write({ [path]: "x\n" }) })).toEqual(REVIEWED);
    },
  );

  it.each([
    ["a rename out of a never-small path", (git) => git("mv", ".claude/skills/s.md", "s.md")],
    ["a binary", (_git, write) => write({ "logo.png": "\0\x01" })],
    ["an empty file", (_git, write) => write({ "src/empty": "" })],
    [
      "a mode change",
      (git) => {
        git("config", "core.filemode", "false"); // else `add -A` takes the file's own mode back
        git("update-index", "--chmod=+x", "src/a.ts");
      },
    ],
  ] satisfies [string, NonNullable<Run["change"]>][])("is reviewed on %s", (_label, change) => {
    expect(preflight({ change })).toEqual(REVIEWED);
  });

  it("adds the project's never-small paths to the built-in ones, and reads an unusable pattern as all of them", () => {
    const profile = (pattern: string) => ({
      ".claude/project.env": `REVIEW_SMALL_PR_LINES=10\nREVIEW_NEVER_SMALL_PATHS='${pattern}'\n`,
    });
    expect(preflight({ main: profile("^src/") })).toEqual(REVIEWED);
    expect(preflight({ main: profile("(") })).toEqual(REVIEWED);
    const builtIn = preflight({ main: profile("^infra/"), change: (_git, write) => write({ "setup.sh": "x\n" }) });
    expect(builtIn).toEqual(REVIEWED);
    expect(preflight({ main: profile("^infra/") }).skip).toBe(true);
  });
});
