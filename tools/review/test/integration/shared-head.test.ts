import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { preflight } from "../fixtures/preflight-run";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

/**
 * The statuses the preflight posts on a push that only rebased PR 1, where the
 * old head has a record and a verdict posted for `pr`.
 */
function postsOnRebase(pr: number, env: Record<string, string> = {}): string[] {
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
  const record = { pr_number: 1, commit_sha: before, timestamp: "1", is_error: false, base_ref: "main" };
  writeFileSync(join(repo, "records", "1.json"), JSON.stringify(record, null, 2));
  git("add", "records");
  git("commit", "-q", "-m", "records");
  git("update-ref", "refs/remotes/origin/ci/review-metrics", "HEAD");
  git("checkout", "-q", "pr");

  const log = join(dir, "log");
  const status = {
    context: "claude-review",
    state: "success",
    description: "no blocking issues",
    target_url: `https://github.com/o/r/actions/runs/1?pr=${pr}`,
  };
  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh
printf '%s\\n' "$*" >> '${log}'
case "$*" in
  *headRefOid*) echo '{"headRefOid":"${head}"}';;
  *baseRefName*) echo '{"baseRefName":"main"}';;
  *--jq*) echo;;
  *commits/${before}/status"?per_page=100") echo '${JSON.stringify({ statuses: [status] })}';;
esac
`,
  );
  chmodSync(join(dir, "gh"), 0o755);
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src/review-preflight.script.ts")], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    timeout: 25_000,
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
      REVIEW_BEFORE_SHA: before,
      REVIEW_AFTER_SHA: head,
      ...env,
    },
  });
  return readFileSync(log, "utf8")
    .split("\n")
    .filter((call) => call.includes("--method POST"));
}

describe("the preflight on a rebase push", () => {
  it("keeps the verdict posted for its own PR", () => {
    const posts = postsOnRebase(1);
    expect(posts).toHaveLength(1);
    expect(posts[0]).toContain("state=success");
    expect(posts[0]).toContain("?pr=1");
  });

  it("keeps none of a verdict posted for another PR", () => {
    expect(postsOnRebase(2)).toEqual([]);
  });

  it("names a budget of one round in the singular", () => {
    const posts = postsOnRebase(2, { REVIEW_MAX_ROUNDS: "1" });
    expect(posts).toHaveLength(1);
    expect(posts[0]).toContain("this PR used its 1 review round;");
  });
});

describe("the preflight on a head this PR already reviewed", () => {
  const again = (headState: string, headPr: number | null) => preflight({ reviewed: "head", headState, headPr });

  it.each(["success", "failure"])("marks the head pending when its %s was posted for another PR", (state) => {
    const { skip, posts } = again(state, 2);
    expect(skip).toBe(true);
    expect(posts).toHaveLength(1);
    expect(posts[0]).toContain("state=pending");
    expect(posts[0]).toContain("another PR's verdict; comment @claude review");
    expect(posts[0]).toContain("?pr=1");
  });

  it.each([
    ["a success posted for this PR", "success", 1],
    ["a status whose link names no PR", "success", null],
    ["another PR's pending status", "pending", 2],
  ] as const)("leaves %s alone", (_name, headState, headPr) => {
    expect(again(headState, headPr)).toMatchObject({ skip: true, posts: [] });
  });

  it("skips and posts nothing when the head's status cannot be read", () => {
    expect(preflight({ reviewed: "head", statusBody: "not json" })).toMatchObject({ skip: true, posts: [] });
  });

  it("carries no verdict over it when a rebase push is replayed", () => {
    const { skip, posts } = preflight({ trigger: "synchronize", push: "rebase", reviewed: "head", headState: "failure", headPr: 2 });
    expect(skip).toBe(true);
    expect(posts).toHaveLength(1);
    expect(posts[0]).toContain("state=pending");
    expect(posts[0]).toContain("another PR's verdict");
  });
});

describe("the preflight on a rebase push to a head another PR posted on", () => {
  it("carries this PR's verdict when it has not reviewed the head", () => {
    const { skip, posts } = preflight({ trigger: "synchronize", push: "rebase", headState: "failure", headPr: 2 });
    expect(skip).toBe(true);
    expect(posts).toHaveLength(1);
    expect(posts[0]).toContain("state=success");
    expect(posts[0]).toContain("?pr=1");
  });
});

describe("the preflight on a push past the budget", () => {
  const overBudget = (headState: string, headPr: number) =>
    preflight({ trigger: "synchronize", reviewed: "completed", headState, headPr, env: { REVIEW_MAX_ROUNDS: "1" } });

  it.each(["success", "failure"])("holds a head whose %s was posted for another PR", (state) => {
    const { posts } = overBudget(state, 2);
    expect(posts).toHaveLength(1);
    expect(posts[0]).toContain("state=pending");
    expect(posts[0]).toContain("this PR used its 1 review round;");
  });

  it.each(["success", "failure"])("keeps a head's %s posted for this PR", (state) => {
    expect(overBudget(state, 1)).toMatchObject({ skip: true, posts: [] });
  });
});
