import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { verdictFile } from "../fixtures/verdict-file";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

const finding = (area: string, tag: string) => ({
  file: "a.ts",
  line: "2",
  area,
  confidence: "high",
  tag,
  rule: "unchecked-input",
  description: `what ${area} saw`,
  body: null,
  suggestion: null,
});

const verdict = JSON.stringify({
  reviewers_spawned: ["correctness", "security"],
  reviewers_returned: ["correctness", "security"],
  review_mode: "full",
  incremental_from_sha: null,
  prior_importants: [],
  findings: [finding("correctness", "important"), finding("security", "important")],
  refuted_findings: [],
  process_issues: [],
});

/**
 * Runs a review script as the workflow does, with `gh` stubbed to log each call,
 * in a checkout whose head changes line 2 of `a.ts`.
 */
function runScript(script: string, env: Record<string, string>) {
  const dir = mkdtempSync(join(tmpdir(), "review-tooling-"));
  const ghLog = join(dir, "gh.log");
  writeFileSync(join(dir, "gh"), `#!/bin/sh\ncat >> "${ghLog}"\necho '{}'\n`);
  chmodSync(join(dir, "gh"), 0o755);
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], {
      cwd: dir,
      encoding: "utf8",
    }).trim();
  const commit = (content: string) => {
    writeFileSync(join(dir, "a.ts"), content);
    git("add", "a.ts");
    git("commit", "-q", "-m", "a");
    return git("rev-parse", "HEAD");
  };
  git("init", "-q");
  const base = commit("one\ntwo\n");
  const head = commit("one\nchanged\n");
  const { GITHUB_STEP_SUMMARY: _summary, ...inherited } = process.env;
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src", script)], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    env: {
      ...inherited,
      PATH: `${dir}:${inherited.PATH ?? ""}`,
      GITHUB_WORKSPACE: dir,
      GITHUB_REPOSITORY: "owner/repo",
      GITHUB_RUN_ID: "1",
      REVIEW_PR_NUMBER: "1",
      REVIEW_COMMIT_SHA: head,
      REVIEW_MERGE_BASE: base,
      REVIEW_STEP_OUTCOME: "success",
      REVIEW_VERDICT_FILE: verdictFile(verdict),
      REVIEW_POSTED_OUTPUT: join(dir, "posted.json"),
      REVIEW_METRICS_OUTPUT: join(dir, "review-metrics.json"),
      ...env,
    },
  });
  const read = (name: string) => {
    try {
      return readFileSync(join(dir, name), "utf8");
    } catch {
      return "";
    }
  };
  return { ghCalls: read("gh.log"), record: read("review-metrics.json") };
}

describe("two reviewers that report one problem", () => {
  it("get one inline comment and one counted finding", () => {
    const { ghCalls } = runScript("post-review.script.ts", {});
    expect(ghCalls.match(/"path":"a\.ts"/g)).toHaveLength(1);
    expect(ghCalls).toContain("1 important finding(s)");
    expect(ghCalls).not.toContain("2 important finding");
  });

  it("are recorded as one finding", () => {
    const record = JSON.parse(runScript("review-metrics.script.ts", {}).record);
    expect(record.schema_version).toBe(18);
    expect(record.findings).toEqual([finding("correctness", "important")]);
  });
});

describe("a review step the usage limit failed", () => {
  const resetsAt = 1_797_181_200;
  const failed = () => {
    const log = join(mkdtempSync(join(tmpdir(), "execution-")), "execution.json");
    writeFileSync(
      log,
      JSON.stringify([{ type: "rate_limit_event", rate_limit_info: { status: "rejected", resetsAt } }]),
    );
    return { REVIEW_STEP_OUTCOME: "failure", REVIEW_VERDICT_FILE: verdictFile(""), REVIEW_EXECUTION_FILE: log };
  };
  const reason = "Not reviewed: usage limit reached, resets 2026-12-13 17:00 UTC; re-run";

  it("names the reset time in the posted review and its status", () => {
    const { ghCalls } = runScript("post-review.script.ts", failed());
    expect(ghCalls).toContain(`${reason}.`);
    expect(ghCalls).toContain(`"description":"${reason}"`);
  });

  it("names it in the record", () => {
    const record = JSON.parse(runScript("review-metrics.script.ts", failed()).record);
    expect(record.incomplete_reason).toBe(reason);
  });

  it("is handed the execution log by the workflow's poster step", () => {
    const workflow = readFileSync(
      fileURLToPath(new URL("../../../../.github/workflows/claude-code-review.yml", import.meta.url)),
      "utf8",
    );
    const poster = /- name: Post review\n.*?src\/post-review\.script\.ts/s.exec(workflow)?.[0];
    expect(poster).toContain("REVIEW_EXECUTION_FILE: ");
  });
});
