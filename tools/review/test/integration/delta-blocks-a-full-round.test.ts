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

/** A repo whose PR adds ten lines and whose last push rewrites line 9, then the poster and the metrics step over it. */
function round(findings: unknown[], withDelta: boolean) {
  const dir = mkdtempSync(join(tmpdir(), "review-delta-"));
  const repo = mkdtempSync(join(tmpdir(), "review-delta-repo-"));
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
  const commit = (lines: string[]) => {
    writeFileSync(join(repo, "app.txt"), lines.map((line) => `${line}\n`).join(""));
    git("add", "app.txt");
    git("commit", "-q", "-m", "c");
    return git("rev-parse", "HEAD");
  };
  const lines = Array.from({ length: 10 }, (_, index) => `line ${index + 1}`);
  git("init", "-q");
  const mergeBase = commit(["start"]);
  const prior = commit(lines);
  commit(lines.map((line, index) => (index === 8 ? "rewritten" : line)));

  const ghLog = join(dir, "gh.log");
  writeFileSync(join(dir, "gh"), `#!/bin/sh\ncat >> "${ghLog}"\necho '{}'\n`);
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
      },
    });
  run("post-review.script.ts");
  run("review-metrics.script.ts");
  const record = JSON.parse(readFileSync(join(dir, "review-metrics.json"), "utf8"));
  return { gh: readFileSync(ghLog, "utf8"), record };
}

describe("a full round with a delta", () => {
  it("counts only the important the delta touches, and marks the other in the record", () => {
    const { gh, record } = round([finding("2"), finding("9")], true);
    expect(gh).toContain('"description":"1 important finding(s)"');
    expect(gh).toContain("1 important finding on code an earlier round read (not blocking)");
    expect(record.findings.map((entry: { blocking?: boolean }) => entry.blocking)).toEqual([false, undefined]);
  });

  it("passes the status when no new important is in the delta", () => {
    expect(round([finding("2")], true).gh).toContain('"description":"no blocking issues"');
  });

  it("blocks on a security important, a finding with no line and a file the head lacks", () => {
    const findings = [finding("2", { area: "security" }), finding(null), finding("2", { file: "gone.txt" })];
    expect(round(findings, true).gh).toContain('"description":"3 important finding(s)"');
  });

  it("blocks on everything with no delta", () => {
    expect(round([finding("2"), finding("9")], false).gh).toContain('"description":"2 important finding(s)"');
  });
});
