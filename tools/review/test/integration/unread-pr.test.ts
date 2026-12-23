import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { noVerdictReason } from "../../src/review-completeness.utils";
import { reviewSummarySchema } from "../../src/review-metrics.schemas";
import { verdictFile } from "../fixtures/verdict-file";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");
const REASON = "Review incomplete: `gh pr view` could not read the PR's title and body; re-run";

// A round that reports no trouble of its own: only the log says what it could not read.
const summary = {
  reviewers_spawned: ["quality"],
  reviewers_returned: ["quality"],
  review_mode: "full",
  incremental_from_sha: null,
  prior_importants: [],
  findings: [],
  refuted_findings: [],
  process_issues: [],
};

type Call = { command: string; failed?: boolean; parent?: string; unflagged?: boolean };

/** An execution log of Bash calls, in the shape of the action's. */
function executionFile(calls: Call[]): string {
  const messages = calls.flatMap(({ command, failed = false, parent = null, unflagged = false }, i) => [
    {
      type: "assistant",
      parent_tool_use_id: parent,
      message: { content: [{ type: "tool_use", id: `toolu_${i}`, name: "Bash", input: { command } }] },
    },
    {
      type: "user",
      parent_tool_use_id: parent,
      message: {
        content: [
          {
            type: "tool_result",
            tool_use_id: `toolu_${i}`,
            is_error: unflagged ? undefined : failed,
            content: failed ? "Exit code 1\n" : "",
          },
        ],
      },
    },
  ]);
  const path = join(mkdtempSync(join(tmpdir(), "execution-")), "execution.json");
  writeFileSync(path, JSON.stringify(messages));
  return path;
}

const reason = (calls: Call[]) => noVerdictReason(reviewSummarySchema.parse(summary), "success", executionFile(calls));

/** Runs a review script as the workflow does, with `gh` stubbed to log each call. */
function runScript(script: string, calls: Call[], env: Record<string, string> = {}) {
  const dir = mkdtempSync(join(tmpdir(), "review-tooling-"));
  const ghLog = join(dir, "gh.log");
  writeFileSync(join(dir, "gh"), `#!/bin/sh\ncat >> "${ghLog}"\necho '{}'\n`);
  chmodSync(join(dir, "gh"), 0o755);
  const { GITHUB_STEP_SUMMARY: _summary, ...inherited } = process.env;
  const run = spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src", script)], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    env: {
      ...inherited,
      PATH: `${dir}:${inherited.PATH ?? ""}`,
      GITHUB_WORKSPACE: dir,
      GITHUB_REPOSITORY: "owner/repo",
      GITHUB_RUN_ID: "1",
      REVIEW_PR_NUMBER: "1",
      REVIEW_COMMIT_SHA: "0".repeat(40),
      REVIEW_STEP_OUTCOME: "success",
      REVIEW_VERDICT_FILE: verdictFile(JSON.stringify(summary)),
      REVIEW_EXECUTION_FILE: executionFile(calls),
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
  return { ghCalls: read("gh.log"), record: read("review-metrics.json"), stdout: run.stdout };
}

const TITLE_AND_BODY = "gh pr view 1 --json title,body";
const HEAD = "gh pr view 1 --json headRefOid -q .headRefOid";
const refused: Call[] = [{ command: TITLE_AND_BODY, failed: true }, { command: HEAD, failed: true }];

describe("a review whose reads of its PR were all refused", () => {
  it("fails the status and says in the summary what it could not read", () => {
    const { ghCalls } = runScript("post-review.script.ts", refused);
    expect(ghCalls).toContain(`"state":"failure"`);
    expect(ghCalls).toContain(`"description":"${REASON}"`);
    expect(ghCalls).toContain(`**${REASON}.**`);
    expect(ghCalls).not.toContain(`"state":"success"`);
    expect(REASON.length).toBeLessThanOrEqual(140);
  });

  it("is recorded as errored", () => {
    const record = JSON.parse(runScript("review-metrics.script.ts", refused).record);
    expect(record).toMatchObject({ is_error: true, incomplete_reason: REASON });
  });
});

describe("a review that read its PR", () => {
  it("passes the status", () => {
    const { ghCalls } = runScript("post-review.script.ts", [{ command: TITLE_AND_BODY }]);
    expect(ghCalls).toContain(`"state":"success"`);
  });
});

describe("the reads that decide", () => {
  it.each<[string, Call[]]>([
    ["only the head was read", [{ command: TITLE_AND_BODY, failed: true }, { command: HEAD }]],
    ["a view naming no field failed", [{ command: "gh pr view 1", failed: true }]],
    ["a `;` hides the read's status", [{ command: `${TITLE_AND_BODY}; git rev-parse HEAD` }]],
    ["a `||` hides it", [{ command: `${TITLE_AND_BODY} || true` }]],
    ["a newline hides it", [{ command: `${TITLE_AND_BODY}\ngit rev-parse HEAD` }]],
    ["a chain ending in the read failed", [{ command: `gh pr diff 1; ${TITLE_AND_BODY}`, failed: true }]],
    ["the fields are quoted", [{ command: 'gh pr view 1 --json "body"', failed: true }]],
    ["a title-only view failed", [{ command: "gh pr view 1 --json title", failed: true }]],
    [
      "only the head's quoted field was read",
      [{ command: TITLE_AND_BODY, failed: true }, { command: 'gh pr view 1 --json "headRefOid"' }],
    ],
    [
      "only the head's field after `=` was read",
      [{ command: TITLE_AND_BODY, failed: true }, { command: "gh pr view 1 --json=headRefOid" }],
    ],
    ["a pipe hides it", [{ command: `${TITLE_AND_BODY} | head -c 100` }]],
    ["a read after `&&` failed", [{ command: `git fetch origin && ${TITLE_AND_BODY}`, failed: true }]],
    ["a `;` follows the `&&` chain", [{ command: `${TITLE_AND_BODY} && echo ok; git rev-parse HEAD` }]],
    ["a comment ends the read's line", [{ command: `${TITLE_AND_BODY} # note\ngit rev-parse HEAD` }]],
    [
      "a comment with an apostrophe precedes it",
      [{ command: `# the PR's title\n${TITLE_AND_BODY} -q '.title'`, failed: true }],
    ],
    [
      "a read after a quoted argument failed",
      [{ command: `git log --grep 'a long quoted pattern'; ${TITLE_AND_BODY}`, failed: true }],
    ],
    ["an escaped quote opens no string", [{ command: `${TITLE_AND_BODY} -q .a\\'; git log --grep \\'x` }]],
    ["a `#` inside a word starts no comment", [{ command: `${TITLE_AND_BODY} -q .a#b; git rev-parse HEAD` }]],
    ["a `&` hides it", [{ command: `${TITLE_AND_BODY} & wait` }]],
    ["the read runs in the background", [{ command: `${TITLE_AND_BODY} &` }]],
  ])("is no verdict when %s", (_name, calls) => {
    expect(reason(calls)).toBe(REASON);
  });

  it.each<[string, Call[]]>([
    ["a retry succeeded", [{ command: TITLE_AND_BODY, failed: true }, { command: TITLE_AND_BODY }]],
    ["the read ends a chain", [{ command: `gh pr diff 1; ${TITLE_AND_BODY}` }]],
    ["only `&&` follows the read", [{ command: `${TITLE_AND_BODY} && git rev-parse HEAD` }]],
    ["a filter holds `|` and `;`", [{ command: `${TITLE_AND_BODY} -q '.title | .; .body'` }]],
    ["only the diff failed", [{ command: "gh pr diff 1", failed: true }]],
    ["only a subagent's read failed", [{ command: TITLE_AND_BODY, failed: true, parent: "toolu_agent" }]],
    ["no read was tried", []],
    ["a newline follows `&&`", [{ command: `${TITLE_AND_BODY} &&\ngit rev-parse HEAD` }]],
    ["a trailing comment holds `;` and `|`", [{ command: `${TITLE_AND_BODY} # title; body | more` }]],
    ["a comment line follows the read", [{ command: `${TITLE_AND_BODY}\n# done` }]],
    ["a newline ends the command", [{ command: `${TITLE_AND_BODY}\n` }]],
    ["a `;` ends the command", [{ command: `${TITLE_AND_BODY};` }]],
    ["a backslash continues the line", [{ command: "gh pr view 1 \\\n  --json title,body" }]],
    ["the second of two reads ends the command", [{ command: "gh pr view 1 --json title; gh pr view 1 --json body" }]],
    ["a double-quoted filter holds `|`", [{ command: `${TITLE_AND_BODY} -q ".title | .body"` }]],
    ["only a search for the command failed", [{ command: 'grep -rn "gh pr view" src', failed: true }]],
    ["the success carries no `is_error`", [{ command: TITLE_AND_BODY, unflagged: true }]],
    ["a `&` belongs to a redirect", [{ command: `${TITLE_AND_BODY} 2>&1` }]],
    ["both streams are redirected", [{ command: `${TITLE_AND_BODY} &> pr.json` }]],
  ])("keeps the verdict when %s", (_name, calls) => {
    expect(reason(calls)).toBeNull();
  });

  it("keeps the verdict without a log", () => {
    expect(noVerdictReason(reviewSummarySchema.parse(summary), "success", "/nonexistent")).toBeNull();
  });

  it.each(["{}", '"x"', "not json"])("keeps the verdict when the log holds %s", (content) => {
    const path = join(mkdtempSync(join(tmpdir(), "execution-")), "execution.json");
    writeFileSync(path, content);
    expect(noVerdictReason(reviewSummarySchema.parse(summary), "success", path)).toBeNull();
  });

  it("does not warn for a step that failed", () => {
    const { stdout } = runScript("post-review.script.ts", [], {
      REVIEW_EXECUTION_FILE: "/nonexistent",
      REVIEW_STEP_OUTCOME: "failure",
    });
    expect(stdout).not.toContain("no readable execution log");
  });

  it("warns that the read is unchecked without a log", () => {
    const { ghCalls, stdout } = runScript("post-review.script.ts", [], { REVIEW_EXECUTION_FILE: "/nonexistent" });
    expect(stdout).toContain("::warning::no readable execution log");
    expect(ghCalls).toContain(`"state":"success"`);
  });

  it("does not warn with a log", () => {
    const { stdout } = runScript("post-review.script.ts", [{ command: TITLE_AND_BODY }]);
    expect(stdout).not.toContain("no readable execution log");
  });
});
