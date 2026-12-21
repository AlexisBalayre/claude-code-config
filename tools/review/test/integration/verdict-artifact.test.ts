import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { verdictFile } from "../fixtures/verdict-file";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");
const WORKFLOW = readFileSync(join(PACKAGE_DIR, "../../.github/workflows/claude-code-review.yml"), "utf8");
const JOB_TOKEN = "value-of-the-job-token";
const OAUTH_TOKEN = "value-of-the-oauth-token";

const verdictQuoting = (description: string) =>
  JSON.stringify({
    reviewers_spawned: ["security"],
    reviewers_returned: ["security"],
    review_mode: "full",
    incremental_from_sha: null,
    prior_importants: [],
    findings: [
      {
        file: "a.ts",
        line: "2",
        area: "security",
        confidence: "high",
        tag: "important",
        rule: null,
        description,
        body: null,
        suggestion: null,
      },
    ],
    refuted_findings: [],
    process_issues: [],
  });

/** What the model job uploads for `verdict`, as `bin/keep-verdict.sh` writes it. */
function keep(verdict: string, tokens = { JOB_TOKEN, OAUTH_TOKEN }): string {
  const path = join(mkdtempSync(join(tmpdir(), "review-tooling-")), "review-verdict.json");
  const run = spawnSync("bash", [join(PACKAGE_DIR, "bin/keep-verdict.sh"), path], {
    encoding: "utf8",
    env: { ...process.env, VERDICT: verdict, ...tokens },
  });
  expect(run.status).toBe(0);
  return readFileSync(path, "utf8");
}

/** Runs a review script as the post job does, with `gh` answered by a stub that logs each call. */
function runScript(script: string, verdictPath: string) {
  const dir = mkdtempSync(join(tmpdir(), "review-tooling-"));
  writeFileSync(join(dir, "gh"), `#!/bin/sh\ncat >> "${join(dir, "gh.log")}"\necho '{}'\n`);
  chmodSync(join(dir, "gh"), 0o755);
  const { GITHUB_STEP_SUMMARY: _summary, ...env } = process.env;
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src", script)], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    env: {
      ...env,
      PATH: `${dir}:${env.PATH ?? ""}`,
      GITHUB_REPOSITORY: "owner/repo",
      GITHUB_RUN_ID: "1",
      REVIEW_PR_NUMBER: "1",
      REVIEW_COMMIT_SHA: "0000000000000000000000000000000000000000",
      REVIEW_STEP_OUTCOME: "success",
      REVIEW_VERDICT_FILE: verdictPath,
      REVIEW_POSTED_OUTPUT: join(dir, "posted.json"),
      REVIEW_METRICS_OUTPUT: join(dir, "review-metrics.json"),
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

describe("a verdict that quotes the job's tokens", () => {
  const quoting = verdictQuoting(`logs ${JOB_TOKEN}, ${OAUTH_TOKEN} and ${JOB_TOKEN} again`);

  it("is posted, with each token redacted", () => {
    const { ghCalls } = runScript("post-review.script.ts", verdictFile(keep(quoting)));
    expect(ghCalls).toContain("logs [redacted], [redacted] and [redacted] again");
    expect(ghCalls).not.toContain(JOB_TOKEN);
    expect(ghCalls).not.toContain(OAUTH_TOKEN);
  });

  it("is kept as it is for a token the job does not have", () => {
    const verdict = verdictQuoting("nothing to hide");
    expect(keep(verdict, { JOB_TOKEN: "", OAUTH_TOKEN: "" })).toBe(verdict);
  });
});

describe("a verdict file that is missing", () => {
  const missing = join(tmpdir(), "no-such-directory", "review-verdict.json");

  it.each([missing, ""])("fails the status (%j)", (path) => {
    const { ghCalls } = runScript("post-review.script.ts", path);
    expect(ghCalls).toContain("Not reviewed: the run left no structured output that matches the schema; re-run.");
    expect(ghCalls).toContain('"state":"failure"');
  });

  it("records the run as errored", () => {
    expect(JSON.parse(runScript("review-metrics.script.ts", missing).record).is_error).toBe(true);
  });
});

describe("the workflow's hand-over between its jobs", () => {
  const job = (name: string) => {
    const from = WORKFLOW.indexOf(`\n  ${name}:\n`);
    const next = /\n  [a-z-]+:\n/g;
    next.lastIndex = from + 1 + name.length;
    return WORKFLOW.slice(from, next.exec(WORKFLOW)?.index);
  };

  it("carries no verdict in a job output", () => {
    const outputs = /\n    outputs:\n((?: {6}.*\n)+)/.exec(job("claude-review"))?.[1];
    expect(outputs).toContain("verdict_id: ${{ steps.upload-verdict.outputs.artifact-id }}");
    expect(outputs).not.toContain("structured_output");
    expect(job("post-review")).not.toContain("structured_output");
  });

  it("gives the redaction the job's two tokens", () => {
    expect(job("claude-review")).toContain(
      "JOB_TOKEN: ${{ github.token }}\n          OAUTH_TOKEN: ${{ secrets.CLAUDE_CODE_OAUTH_TOKEN }}\n",
    );
  });

  it("downloads each of a run's own files by artifact id", () => {
    for (const id of [
      "needs.claude-review.outputs.verdict_id",
      "needs.claude-review.outputs.execution_id",
      "needs.post-review.outputs.metrics_id",
    ]) {
      expect(WORKFLOW).toContain(`artifact-ids: \${{ ${id} }}\n          merge-multiple: true`);
    }
  });

  it("names a run's record and artifacts for the attempt", () => {
    for (const name of ["review-verdict", "review-execution", "review-metrics"]) {
      expect(WORKFLOW).toContain(`name: ${name}-\${{ github.run_attempt }}`);
    }
    expect(job("persist-metrics")).toContain('path="records/${RUN_ID}-${ATTEMPT}.json"');
  });
});
