import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

/** The preflight's outputs for a PR at `trigger`, whose parent head has a record when `recorded`. */
function preflight(comment: string, trigger = "comment", recorded = true, file = "app.txt") {
  const dir = mkdtempSync(join(tmpdir(), "preflight-"));
  const repo = mkdtempSync(join(tmpdir(), "preflight-repo-"));
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
  const commit = (content: string) => {
    writeFileSync(join(repo, file), content);
    git("add", file);
    git("commit", "-q", "-m", "c");
    return git("rev-parse", "HEAD");
  };
  git("init", "-q", "-b", "pr");
  const workflow = ".github/workflows/review.yml";
  mkdirSync(join(repo, ".claude"));
  mkdirSync(join(repo, ".github/workflows"), { recursive: true });
  writeFileSync(join(repo, ".claude/project.env"), "GENERATED_PATHS_REGEX='^app\\.txt$'\n");
  writeFileSync(join(repo, workflow), "on: pull_request\n");
  git("add", ".claude", ".github");
  const start = commit("start\n");
  git("update-ref", "refs/remotes/origin/main", start);
  const prior = commit("one\n");
  const head = commit("two\n");

  git("checkout", "-q", "--orphan", "metrics");
  git("rm", "-rqf", ".");
  mkdirSync(join(repo, "records"));
  const record = { pr_number: 1, commit_sha: prior, timestamp: "1", is_error: false, base_ref: "main" };
  writeFileSync(join(repo, "records", "1.json"), JSON.stringify(record, null, 2));
  git("add", "records");
  git("commit", "-q", "-m", "records");
  if (recorded) git("update-ref", "refs/remotes/origin/ci/review-metrics", "HEAD");
  // Local branches with the remote refs' short names, which only a full ref name gets past.
  git("update-ref", "refs/heads/origin/main", "HEAD");
  git("update-ref", "refs/heads/origin/ci/review-metrics", start);
  git("checkout", "-q", "pr");

  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh\ncase "$*" in *headRefOid*) echo '{"headRefOid":"${head}"}';; *baseRefName*) echo '{"baseRefName":"main"}';; esac\n`,
  );
  chmodSync(join(dir, "gh"), 0o755);
  const output = join(dir, "output");
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src/review-preflight.script.ts")], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    // A wait for a late record is killed here, before the Mode line is written.
    timeout: 25_000,
    env: {
      ...process.env,
      PATH: `${dir}:${process.env.PATH ?? ""}`,
      GITHUB_WORKSPACE: repo,
      GITHUB_OUTPUT: output,
      GITHUB_REPOSITORY: "o/r",
      GITHUB_SHA: head,
      GITHUB_WORKFLOW_REF: `o/r/${workflow}@refs/heads/main`,
      REVIEW_DEFAULT_BRANCH: "main",
      REVIEW_PR_NUMBER: "1",
      REVIEW_TRIGGER: trigger,
      REVIEW_COMMENT: comment,
    },
  });
  return readFileSync(output, "utf8");
}

describe("the preflight's Mode line", () => {
  it("names the prior record on a requested full round", () => {
    expect(preflight("@claude review full")).toContain(
      "mode_line=Mode: full (prior record: records/1.json on origin/ci/review-metrics)\n",
    );
  });

  it("reads the generated paths from the base branch's profile", () => {
    expect(preflight("@claude review full")).toContain("skipped_line=Skipped files: app.txt\n");
  });

  it("types the delta for the reviewers' tiers", () => {
    expect(preflight("@claude review full")).toContain("diff_type=mixed\n");
    expect(preflight("@claude review full", "comment", true, "notes.md")).toContain("diff_type=docs-only\n");
  });

  it("resolves a push with no record without waiting for one", () => {
    expect(preflight("", "synchronize", false)).toContain("mode_line=Mode: full\n");
  });
});
