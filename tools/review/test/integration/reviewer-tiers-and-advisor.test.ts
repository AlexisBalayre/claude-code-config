import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

const tiers = [
  { area: "correctness", model: "sonnet", effort: "medium", reason: "small" },
  { area: "validator", model: "sonnet", effort: "medium", reason: "default" },
];

const verdict = JSON.stringify({
  reviewers_spawned: ["correctness"],
  reviewers_returned: ["correctness"],
  reviewer_tiers: tiers,
  diff_type: "mixed",
  review_mode: "full",
  incremental_from_sha: null,
  prior_importants: [],
  findings: [],
  refuted_findings: [
    {
      file: "a.ts",
      line: "2",
      area: "correctness",
      confidence: "high",
      tag: "important",
      description: "d",
      refutation: "no",
    },
  ],
  process_issues: [],
});

const assistant = (block: object, parent: string | null = null) => ({
  type: "assistant",
  parent_tool_use_id: parent,
  message: { content: [block] },
});
const advisorCall = (id: string) => ({ type: "server_tool_use", id, name: "advisor", input: {} });
const result = { type: "result", subtype: "success", total_cost_usd: 1 };

/** The record `review-metrics.script.ts` writes for `verdict` over an execution log holding `messages`. */
function record(messages: object[]) {
  const dir = mkdtempSync(join(tmpdir(), "review-tiers-"));
  const execution = join(dir, "execution.json");
  writeFileSync(execution, JSON.stringify(messages));
  const output = join(dir, "record.json");
  const { GITHUB_STEP_SUMMARY: _summary, ...inherited } = process.env;
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src/review-metrics.script.ts")], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    env: {
      ...inherited,
      REVIEW_STEP_OUTCOME: "success",
      REVIEW_STRUCTURED_OUTPUT: verdict,
      REVIEW_EXECUTION_FILE: execution,
      REVIEW_DIFF_TYPE: "mixed",
      REVIEW_METRICS_OUTPUT: output,
    },
  });
  return JSON.parse(readFileSync(output, "utf8"));
}

describe("the record of a round's tiers and advisor calls", () => {
  it("counts the orchestrator's advisor calls once each, and no subagent's", () => {
    const messages = [
      assistant(advisorCall("srvtoolu_1")),
      assistant(advisorCall("srvtoolu_1")),
      assistant(advisorCall("srvtoolu_2"), "toolu_reviewer"),
      result,
    ];
    expect(record(messages).advisor_calls).toBe(1);
  });

  it("lists a floor miss and a skipped advisor call without failing the round", () => {
    const written = record([assistant({ type: "text", text: "done" }), result]);
    expect(written).toMatchObject({
      reviewer_tiers: tiers,
      diff_type: "mixed",
      advisor_calls: 0,
      is_error: false,
      incomplete_reason: null,
    });
    expect(written.process_issues.map((issue: { description: string }) => issue.description)).toEqual([
      "correctness ran on sonnet at medium, below the Opus medium floor for a mixed diff: small",
      "no advisor call before consolidating 1 important finding(s)",
    ]);
  });
});
