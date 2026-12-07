import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

const finding = (line: string | null, over: Record<string, unknown> = {}) => ({
  file: "app.txt",
  line,
  area: "correctness",
  confidence: "high",
  tag: "important",
  description: `finding at ${line}`,
  body: null,
  suggestion: null,
  ...over,
});

interface Options {
  env?: Record<string, string>;
  gh?: string;
  /** A further push on top of the delta; returns the env it changes. */
  push?: (git: (...args: string[]) => string, commit: (file: string, content: string) => string) => Record<string, string>;
}

/** A repo whose PR adds ten lines and whose last push rewrites line 9, then the poster and the metrics step over it. */
function round(findings: unknown[], withDelta: boolean, options: Options = {}) {
  const dir = mkdtempSync(join(tmpdir(), "review-delta-"));
  const repo = mkdtempSync(join(tmpdir(), "review-delta-repo-"));
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
  const commitFile = (file: string, content: string) => {
    writeFileSync(join(repo, file), content);
    git("add", "--", `:(literal)${file}`);
    git("commit", "-q", "-m", "c");
    return git("rev-parse", "HEAD");
  };
  const commit = (lines: string[]) => commitFile("app.txt", lines.map((line) => `${line}\n`).join(""));
  const lines = Array.from({ length: 10 }, (_, index) => `line ${index + 1}`);
  git("init", "-q");
  const mergeBase = commit(["start"]);
  const prior = commit(lines);
  commit(lines.map((line, index) => (index === 8 ? "rewritten" : line)));
  const pushed = options.push?.(git, commitFile) ?? {};

  const ghLog = join(dir, "gh.log");
  writeFileSync(join(dir, "gh"), `#!/bin/sh\ncat >> "${ghLog}"\n${options.gh ?? ""}\necho '{}'\n`);
  chmodSync(join(dir, "gh"), 0o755);
  const { GITHUB_STEP_SUMMARY: _summary, GITHUB_OUTPUT: _output, ...env } = process.env;
  const run = (script: string) =>
    spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src", script)], {
      cwd: PACKAGE_DIR,
      encoding: "utf8",
      env: {
        ...env,
        PATH: `${dir}:${env.PATH ?? ""}`,
        GITHUB_WORKSPACE: repo,
        GITHUB_REPOSITORY: "owner/repo",
        GITHUB_RUN_ID: "1",
        REVIEW_PR_NUMBER: "1",
        REVIEW_COMMIT_SHA: "0000000000000000000000000000000000000000",
        REVIEW_MERGE_BASE: mergeBase,
        REVIEW_DELTA_BASE: withDelta ? prior : "",
        REVIEW_STEP_OUTCOME: "success",
        REVIEW_STRUCTURED_OUTPUT: JSON.stringify({
          reviewers_spawned: ["correctness"],
          reviewers_returned: ["correctness"],
          review_mode: "full",
          incremental_from_sha: null,
          prior_importants: [],
          findings,
          refuted_findings: [],
          process_issues: [],
        }),
        REVIEW_POSTED_OUTPUT: join(dir, "posted.json"),
        REVIEW_POSTED_INPUT: join(dir, "posted.json"),
        REVIEW_METRICS_OUTPUT: join(dir, "review-metrics.json"),
        ...pushed,
        ...options.env,
      },
    });
  run("post-review.script.ts");
  run("review-metrics.script.ts");
  const record = JSON.parse(readFileSync(join(dir, "review-metrics.json"), "utf8"));
  return { gh: readFileSync(ghLog, "utf8"), record };
}

describe("a full round with a delta", () => {
  it("counts only the important the delta touches, and marks the other in the record", () => {
    const { gh, record } = round([finding("2"), finding("9"), finding("3", { tag: "nit" })], true);
    expect(gh).toContain('"description":"1 important finding(s)"');
    expect(gh).toContain("1 important finding on code an earlier round read (not blocking)");
    expect(record.findings.map((entry: { blocking?: boolean }) => entry.blocking)).toEqual([false, undefined, undefined]);
  });

  it("passes the status when no new important is in the delta", () => {
    const { gh } = round([finding("2")], true);
    expect(gh).toContain('"description":"no blocking issues"');
    expect(gh).toContain("1 important finding on code an earlier round read (not blocking)");
  });

  it("blocks on a security important, a finding with no line and a file the head lacks", () => {
    const findings = [finding("2", { area: "security" }), finding(null), finding("2", { file: "gone.txt" })];
    expect(round(findings, true).gh).toContain('"description":"3 important finding(s)"');
  });

  it("blocks on everything with no delta", () => {
    expect(round([finding("2"), finding("9")], false).gh).toContain('"description":"2 important finding(s)"');
  });

  it("marks nothing as not blocking when the review could not be posted", () => {
    const { record } = round([finding("2")], true, { gh: 'case "$*" in *pulls/1/reviews*) exit 1;; esac' });
    expect(record.findings[0].blocking).toBeUndefined();
  });

  it("blocks on everything when the reviewed commit has no merge base", () => {
    const { gh } = round([finding("2"), finding("9")], true, { env: { REVIEW_MERGE_BASE: "" } });
    expect(gh).toContain('"description":"2 important finding(s)"');
  });

  it.each([
    { merged: "the trunk", onTrunk: true, file: "side.txt", description: "no blocking issues" },
    { merged: "another branch", onTrunk: false, file: "app.txt", description: "1 important finding(s)" },
  ])("after a merge of $merged, reads $description", ({ onTrunk, file, description }) => {
    const { gh } = round([finding("1", { file })], true, {
      push: (git, commitFile) => {
        const head = git("rev-parse", "HEAD");
        git("checkout", "-q", "--detach", "HEAD~2");
        const side = commitFile("side.txt", "from the side\n");
        if (onTrunk) git("update-ref", "refs/remotes/origin/main", side);
        else git("update-ref", "refs/remotes/origin/main", git("rev-parse", "HEAD~1"));
        git("checkout", "-q", "--detach", head);
        git("merge", "-q", "--no-edit", side);
        return { BASE_REF: "main", REVIEW_MERGE_BASE: git("merge-base", "origin/main", "HEAD") };
      },
    });
    expect(gh).toContain(`"description":"${description}"`);
  });

  it("blocks on a file whose diff cannot be read", () => {
    const { gh } = round([finding("1", { file: "big.txt" })], true, {
      push: (_git, commitFile) => {
        commitFile("big.txt", `${"x".repeat(2_000_000)}\n`);
        return {};
      },
    });
    expect(gh).toContain('"description":"1 important finding(s)"');
  });

  it("reads a file name that looks like pathspec magic as the name", () => {
    const { gh } = round([finding("1", { file: ":evil.txt" })], true, {
      push: (_git, commitFile) => {
        commitFile(":evil.txt", "new\n");
        return {};
      },
    });
    expect(gh).toContain('"description":"1 important finding(s)"');
  });
});
