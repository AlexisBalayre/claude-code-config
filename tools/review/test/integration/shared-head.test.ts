import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

interface Heads {
  before: string;
  head: string;
}

/**
 * The `gh` calls of the preflight on a push to PR 1 that only rebased it, where
 * `before` has a record and `open` lists the open PRs.
 */
function preflight(opts: {
  open: (heads: Heads) => { number: number; headRefOid: string }[];
  carry?: boolean;
  headStatus?: string;
  maxRounds?: string;
}) {
  const dir = mkdtempSync(join(tmpdir(), "shared-head-"));
  const repo = mkdtempSync(join(tmpdir(), "shared-head-repo-"));
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
  const commit = (file: string, content: string) => {
    writeFileSync(join(repo, file), content);
    git("add", file);
    git("commit", "-q", "-m", "c");
    return git("rev-parse", "HEAD");
  };
  git("init", "-q", "-b", "pr");
  const workflow = ".github/workflows/review.yml";
  mkdirSync(join(repo, ".github/workflows"), { recursive: true });
  writeFileSync(join(repo, workflow), "on: pull_request\n");
  git("add", ".github");
  const start = commit("app.txt", "start\n");
  const before = commit("app.txt", "change\n");
  git("update-ref", "refs/heads/before", before);
  git("checkout", "-q", "-b", "base", start);
  git("update-ref", "refs/remotes/origin/main", commit("other.txt", "moved\n"));
  git("checkout", "-q", "pr");
  git("rebase", "-q", "base");
  const head = git("rev-parse", "HEAD");
  git("remote", "add", "origin", repo);

  git("checkout", "-q", "--orphan", "metrics");
  git("rm", "-rqf", ".");
  mkdirSync(join(repo, "records"));
  const record = { pr_number: 1, commit_sha: before, timestamp: "1", is_error: false };
  writeFileSync(join(repo, "records", "1.json"), JSON.stringify(record, null, 2));
  git("add", "records");
  git("commit", "-q", "-m", "records");
  git("update-ref", "refs/remotes/origin/ci/review-metrics", "HEAD");
  git("checkout", "-q", "pr");

  const log = join(dir, "log");
  const verdict = JSON.stringify({
    statuses: [{ context: "claude-review", state: "success", description: "no blocking issues" }],
  });
  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh
printf '%s\\n' "$*" >> '${log}'
case "$*" in
  "pr list"*) echo '${JSON.stringify(opts.open({ before, head }))}';;
  *headRefOid*) echo '{"headRefOid":"${head}"}';;
  *baseRefName*) echo '{"baseRefName":"main"}';;
  *--jq*) printf '%s\\n' '${opts.headStatus ?? ""}';;
  *commits/${before}/status*) echo '${verdict}';;
esac
`,
  );
  chmodSync(join(dir, "gh"), 0o755);
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src/review-preflight.script.ts")], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    timeout: 10_000,
    env: {
      ...process.env,
      PATH: `${dir}:${process.env.PATH ?? ""}`,
      GITHUB_WORKSPACE: repo,
      GITHUB_OUTPUT: join(dir, "output"),
      GITHUB_REPOSITORY: "o/r",
      GITHUB_SHA: head,
      GITHUB_WORKFLOW_REF: `o/r/${workflow}@refs/heads/main`,
      REVIEW_DEFAULT_BRANCH: "main",
      REVIEW_PR_NUMBER: "1",
      REVIEW_TRIGGER: "synchronize",
      REVIEW_COMMENT: "",
      REVIEW_BEFORE_SHA: opts.carry === false ? "" : before,
      REVIEW_AFTER_SHA: head,
      REVIEW_MAX_ROUNDS: opts.maxRounds ?? "",
    },
  });
  const calls = readFileSync(log, "utf8").split("\n");
  return { calls, posts: calls.filter((call) => call.includes("--method POST")) };
}

const own = ({ head }: Heads) => [{ number: 1, headRefOid: head }];

describe("the preflight on a rebase push", () => {
  it("keeps the verdict when only its own PR heads the commits", () => {
    const { calls, posts } = preflight({ open: own });
    expect(calls.some((call) => call.startsWith("pr list --state open "))).toBe(true);
    expect(posts).toHaveLength(1);
    expect(posts[0]).toContain("state=success");
  });

  it.each(["before", "head"] as const)("keeps none when another PR heads the %s commit", (which) => {
    const { posts } = preflight({ open: (heads) => [...own(heads), { number: 2, headRefOid: heads[which] }] });
    expect(posts).toEqual([]);
  });
});

describe("the preflight on a PR over its round budget", () => {
  const spent = { carry: false, maxRounds: "1", headStatus: "success\tno blocking issues" };

  it("keeps the verdict of a head of its own", () => {
    expect(preflight({ ...spent, open: own }).posts).toEqual([]);
  });

  it("holds over the verdict of a head another PR shares", () => {
    const { posts } = preflight({ ...spent, open: (heads) => [...own(heads), { number: 2, headRefOid: heads.head }] });
    expect(posts).toHaveLength(1);
    expect(posts[0]).toContain("state=pending");
  });
});
