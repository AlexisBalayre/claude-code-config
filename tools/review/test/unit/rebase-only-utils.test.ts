import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isRebaseOnly, successVerdict } from "@src/rebase-only.utils";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const LINES = "abcdefghijklmnop".split("").join("\n") + "\n";
let repo: string;

function git(...args: string[]): string {
  return execFileSync("git", args, {
    cwd: repo,
    encoding: "utf8",
    env: {
      PATH: process.env.PATH,
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_AUTHOR_NAME: "t",
      GIT_AUTHOR_EMAIL: "t@t",
      GIT_COMMITTER_NAME: "t",
      GIT_COMMITTER_EMAIL: "t@t",
    },
  }).trim();
}

function commit(content: string, message: string): string {
  writeFileSync(join(repo, "f"), content);
  git("commit", "-qam", message);
  return git("rev-parse", "HEAD");
}

// `origin/main` is a plain branch of this repo, which is all the code reads.
function moveBase(content: string): string {
  git("checkout", "-q", "main");
  const sha = commit(content, "base moves");
  git("update-ref", "refs/remotes/origin/main", sha);
  return sha;
}

function check(before: string, head: string): boolean {
  return isRebaseOnly({ cwd: repo, baseRef: "main", before, head, mergeBase: git("merge-base", head, "origin/main") });
}

beforeAll(() => {
  repo = mkdtempSync(join(tmpdir(), "rebase-only-"));
  git("init", "-q", "-b", "main");
  writeFileSync(join(repo, "f"), LINES);
  git("add", "f");
  git("commit", "-qm", "root");
  git("update-ref", "refs/remotes/origin/main", "HEAD");
});

afterAll(() => rmSync(repo, { recursive: true, force: true }));

describe("a push on a PR", () => {
  it("is rebase only when the same patch sits on a newer base", () => {
    git("checkout", "-q", "-b", "same-patch", "main");
    const before = commit(LINES.replace("d\n", "D\n"), "change d");
    moveBase(`z\n${LINES}`);
    git("checkout", "-q", "same-patch");
    git("rebase", "-q", "origin/main");
    expect(check(before, git("rev-parse", "HEAD"))).toBe(true);
  });

  it("is not rebase only when the patch itself changed", () => {
    git("checkout", "-q", "-b", "other-patch", "main");
    const before = commit(LINES.replace("d\n", "D\n"), "change d");
    const head = commit(LINES.replace("d\n", "E\n"), "change d differently");
    expect(check(before, head)).toBe(false);
  });

  it("is not rebase only when the patch only changed whitespace", () => {
    git("checkout", "-q", "-b", "whitespace", "main");
    const before = commit(LINES.replace("d\n", "D\n"), "change d");
    const head = commit(LINES.replace("d\n", "D \n"), "trailing space");
    expect(check(before, head)).toBe(false);
  });

  it("is not rebase only when the previous head is not a local object", () => {
    expect(check("1".repeat(40), git("rev-parse", "main"))).toBe(false);
  });

  it("is not rebase only when the patch is empty", () => {
    const head = git("rev-parse", "origin/main");
    expect(check(head, head)).toBe(false);
  });
});

describe("successVerdict", () => {
  const status = (...statuses: unknown[]) => ({ state: "success", statuses });

  it("reads the description of a success claude-review status", () => {
    const payload = status(
      { context: "ci", state: "failure", description: "red" },
      { context: "claude-review", state: "success", description: "2 important finding(s)" },
    );
    expect(successVerdict(payload)).toBe("2 important finding(s)");
  });

  it("yields nothing when the claude-review status is not success", () => {
    expect(successVerdict(status({ context: "claude-review", state: "pending", description: "x" }))).toBeNull();
  });

  it("yields nothing when the head has no claude-review status", () => {
    expect(successVerdict(status({ context: "ci", state: "success", description: "x" }))).toBeNull();
  });

  it("yields nothing when the status has no description", () => {
    expect(successVerdict(status({ context: "claude-review", state: "success", description: null }))).toBeNull();
  });

  it("yields nothing for a payload that is not a combined status", () => {
    expect(successVerdict([])).toBeNull();
    expect(successVerdict(null)).toBeNull();
  });
});
