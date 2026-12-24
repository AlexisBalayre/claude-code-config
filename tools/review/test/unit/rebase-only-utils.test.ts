import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isRebaseOnly, ownReviewState, replayOnTrunk, successVerdict, verdictLink } from "@src/rebase-only.utils";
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

function moveBase(content: string): string {
  git("checkout", "-q", "main");
  const sha = commit(content, "base moves");
  git("update-ref", "refs/remotes/origin/main", sha);
  return sha;
}

function check(before: string, head: string): boolean {
  return isRebaseOnly({ cwd: repo, baseRef: "main", before, head, mergeBase: git("merge-base", head, "refs/remotes/origin/main") });
}

beforeAll(() => {
  repo = mkdtempSync(join(tmpdir(), "rebase-only-"));
  git("init", "-q", "-b", "main");
  writeFileSync(join(repo, "f"), LINES);
  git("add", "f");
  git("commit", "-qm", "root");
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  // A local branch with the trunk's short name, sharing no history with it.
  git("update-ref", "refs/heads/origin/main", git("commit-tree", "HEAD^{tree}", "-m", "orphan"));
});

afterAll(() => rmSync(repo, { recursive: true, force: true }));

describe("a push on a PR", () => {
  it("is rebase only when the same patch sits on a newer base", () => {
    git("checkout", "-q", "-b", "same-patch", "main");
    const before = commit(LINES.replace("d\n", "D\n"), "change d");
    moveBase(`z\n${LINES}`);
    git("checkout", "-q", "same-patch");
    git("rebase", "-q", "refs/remotes/origin/main");
    expect(check(before, git("rev-parse", "HEAD"))).toBe(true);
  });

  const edited = (from: string, to: string) => readFileSync(join(repo, "f"), "utf8").replace(from, to);

  function mergeBaseChange(branch: string, patch: [string, string], change: [string, string]): boolean {
    git("checkout", "-q", "-b", branch, "main");
    const before = commit(edited(...patch), "patch");
    git("checkout", "-q", "main");
    moveBase(edited(...change));
    git("checkout", "-q", branch);
    git("merge", "-q", "--no-edit", "refs/remotes/origin/main");
    return check(before, git("rev-parse", "HEAD"));
  }

  it("is rebase only when a base merge changes lines away from the patch", () => {
    expect(mergeBaseChange("base-merge", ["d\n", "D\n"], ["o\n", "O\n"])).toBe(true);
  });

  // A known limit: the patch id covers context lines.
  it("is not rebase only when a base merge changes a context line of the patch", () => {
    expect(mergeBaseChange("context-merge", ["m\n", "M\n"], ["k\n", "K\n"])).toBe(false);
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
    const head = git("rev-parse", "refs/remotes/origin/main");
    expect(check(head, head)).toBe(false);
  });
});

describe("replayOnTrunk", () => {
  const edit = (from: string, to: string, message: string) =>
    commit(readFileSync(join(repo, "f"), "utf8").replace(from, to), message);

  function moveTrunk(from: string, to: string): void {
    git("checkout", "-q", "main");
    git("update-ref", "refs/remotes/origin/main", edit(from, to, "trunk moves"));
  }

  function replay(prior: string): string | null {
    return replayOnTrunk({ cwd: repo, baseRef: "main", prior, mergeBase: git("merge-base", "HEAD", "refs/remotes/origin/main") });
  }

  it("leaves out what a trunk merge brought in", () => {
    git("checkout", "-q", "-b", "trunk-merge", "main");
    const prior = edit("g\n", "G\n", "change g");
    moveTrunk("b\n", "B\n");
    git("checkout", "-q", "trunk-merge");
    git("merge", "-q", "--no-edit", "refs/remotes/origin/main");
    edit("n\n", "N\n", "change n");
    const base = replay(prior);
    expect(base).not.toBeNull();
    expect(git("diff", `${base}..HEAD`)).toBe(git("diff", "HEAD~1..HEAD"));
  });

  it("leaves out a merge commit of the trunk's own history", () => {
    git("checkout", "-q", "-b", "side", "main");
    edit("c\n", "C\n", "side change");
    git("checkout", "-q", "main");
    git("merge", "-q", "--no-ff", "--no-edit", "side");
    git("update-ref", "refs/remotes/origin/main", "HEAD");
    git("checkout", "-q", "-b", "trunk-history", "HEAD~1");
    const prior = edit("h\n", "H\n", "change h");
    git("merge", "-q", "--no-edit", "refs/remotes/origin/main");
    expect(git("diff", `${replay(prior)}..HEAD`)).toBe("");
  });

  it("refuses a merge of a branch the trunk does not hold", () => {
    git("checkout", "-q", "-b", "elsewhere", "main");
    edit("e\n", "E\n", "unmerged change");
    git("checkout", "-q", "-b", "merges-elsewhere", "main");
    const prior = edit("i\n", "I\n", "change i");
    git("merge", "-q", "--no-edit", "elsewhere");
    expect(replay(prior)).toBeNull();
  });

  it("refuses a trunk merge whose replay conflicts", () => {
    git("checkout", "-q", "-b", "conflict", "main");
    const prior = edit("j\n", "J1\n", "change j");
    moveTrunk("j\n", "J2\n");
    git("checkout", "-q", "conflict");
    expect(() => git("merge", "-q", "--no-edit", "refs/remotes/origin/main")).toThrow();
    writeFileSync(join(repo, "f"), readFileSync(join(repo, "f"), "utf8").replace(/<<<<<<<[\s\S]*>>>>>>> [^\n]*\n/, "J3\n"));
    git("commit", "-qam", "resolve");
    expect(replay(prior)).toBeNull();
  });
});

describe("ownReviewState", () => {
  const status = (target_url: string | null) => ({
    statuses: [{ context: "claude-review", state: "failure", description: "x", target_url }],
  });

  it("reads the state of a status posted for the PR", () => {
    expect(ownReviewState(status(verdictLink("o/r", "1", 5)), "5")).toBe("failure");
  });

  it("yields nothing for a status posted for another PR, or for none it names", () => {
    for (const link of [verdictLink("o/r", "1", 15), "https://github.com/o/r/actions/runs/1", null]) {
      expect(ownReviewState(status(link), "5")).toBeNull();
    }
  });

  it("yields nothing when the head has no claude-review status", () => {
    expect(ownReviewState({ statuses: [] }, "5")).toBeNull();
    expect(ownReviewState(null, "5")).toBeNull();
  });
});

describe("successVerdict", () => {
  const status = (...statuses: unknown[]) => ({ state: "success", statuses });
  const review = (state: string, description: string | null) => ({
    context: "claude-review",
    state,
    description,
    target_url: verdictLink("o/r", "1", 5),
  });

  it("reads the description of a success claude-review status posted for the PR", () => {
    const payload = status(
      { context: "ci", state: "failure", description: "red" },
      review("success", "2 important finding(s)"),
    );
    expect(successVerdict(payload, "5")).toBe("2 important finding(s)");
    expect(successVerdict(payload, "6")).toBeNull();
  });

  it("yields nothing when the claude-review status is not success", () => {
    expect(successVerdict(status(review("pending", "x")), "5")).toBeNull();
  });

  it("yields nothing when the head has no claude-review status", () => {
    expect(successVerdict(status({ context: "ci", state: "success", description: "x" }), "5")).toBeNull();
  });

  it("yields nothing when the status has no description", () => {
    expect(successVerdict(status(review("success", null)), "5")).toBeNull();
  });

  it("yields nothing for a payload that is not a combined status", () => {
    expect(successVerdict([], "5")).toBeNull();
    expect(successVerdict(null, "5")).toBeNull();
  });
});
