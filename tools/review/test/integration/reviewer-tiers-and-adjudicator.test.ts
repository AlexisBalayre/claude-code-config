import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { verdictFile } from "../fixtures/verdict-file";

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
const agentCall = (id: string, subagent_type = "review:review-adjudicator") => ({
  type: "tool_use",
  id,
  name: "Agent",
  input: { subagent_type },
});
const failure = (id: string) => ({
  type: "user",
  parent_tool_use_id: null,
  message: { content: [{ type: "tool_result", tool_use_id: id, is_error: true, content: "API Error" }] },
});
const result = { type: "result", subtype: "success", total_cost_usd: 1 };

const descriptions = (issues: { description: string }[]) => issues.map((issue) => issue.description);

/** The record `review-metrics.script.ts` writes for `verdict` over an execution log holding `messages`. */
function record(messages: object[], { summary = {}, env = {} } = {}) {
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
      REVIEW_VERDICT_FILE: verdictFile(JSON.stringify({ ...JSON.parse(verdict), ...summary })),
      REVIEW_EXECUTION_FILE: execution,
      REVIEW_DIFF_TYPE: "mixed",
      REVIEW_METRICS_OUTPUT: output,
      ...env,
    },
  });
  return JSON.parse(readFileSync(output, "utf8"));
}

describe("the record of a round's tiers and adjudicator calls", () => {
  it("counts the orchestrator's adjudicator calls once each, and no subagent's", () => {
    const messages = [
      assistant(agentCall("toolu_1")),
      assistant(agentCall("toolu_1")),
      assistant(agentCall("toolu_2"), "toolu_reviewer"),
      assistant(agentCall("toolu_3", "review:review-validator")),
      assistant({ ...agentCall("toolu_4"), name: "Skill" }),
      result,
    ];
    expect(record(messages).adjudicator_calls).toBe(1);
  });

  it("counts no failed call, and the retry that follows one", () => {
    const failed = [assistant(agentCall("toolu_1")), failure("toolu_1")];
    expect(record([...failed, result]).adjudicator_calls).toBe(0);
    expect(record([...failed, assistant(agentCall("toolu_2")), result]).adjudicator_calls).toBe(1);
  });

  it("lists a floor miss and a skipped adjudicator call without failing the round", () => {
    const written = record([assistant({ type: "text", text: "done" }), result]);
    expect(written).toMatchObject({
      reviewer_tiers: tiers,
      diff_type: "mixed",
      adjudicator_calls: 0,
      is_error: false,
      incomplete_reason: null,
    });
    expect(descriptions(written.process_issues)).toEqual([
      "correctness ran on sonnet at medium, below the Opus medium floor for a mixed diff: small",
      "no adjudicator call returned before consolidating 1 important finding(s)",
    ]);
  });

  it("sizes the floor by the preflight's Changed lines line", () => {
    // Opus at medium passes a small change, so only the line's size can list it.
    const written = record([result], {
      summary: { reviewer_tiers: [{ ...tiers[0], model: "opus" }, tiers[1]] },
      env: { REVIEW_CHANGED_LINE: "Changed lines: 101 across 1 reviewable files" },
    });
    expect(descriptions(written.process_issues)).toContain(
      "correctness ran on opus at medium, below the Opus high floor for a mixed diff: small",
    );
  });

  it("names the missing size of an unsized round without failing it", () => {
    // A preflight that cannot size the change emits neither the diff type nor the line.
    const written = record([result], {
      summary: { reviewer_tiers: [{ ...tiers[0], model: "opus" }, tiers[1]] },
      env: { REVIEW_DIFF_TYPE: "", REVIEW_CHANGED_LINE: "" },
    });
    expect(written).toMatchObject({ is_error: false, incomplete_reason: null });
    expect(descriptions(written.process_issues)).toContain(
      "no readable `Changed lines:` line, so correctness at medium could not be checked against the small-change floor",
    );
  });

  it("types the round by the preflight's Diff type, not the model's echo", () => {
    const written = record([result], { summary: { diff_type: "docs-only" } });
    expect(written.diff_type).toBe("mixed");
    expect(descriptions(written.process_issues)).toContain(
      "diff_type says docs-only where the preflight's Diff type line said mixed",
    );
  });

  it("keeps the model's own process issues ahead of its own checks'", () => {
    const own = { component: "orchestrator", description: "no compiler in the checkout" };
    const written = record([result], { summary: { process_issues: [own] } });
    expect(written.process_issues[0]).toEqual(own);
    expect(written.process_issues).toHaveLength(3);
  });

  it("claims no adjudicator count, and no skipped call, without an execution log", () => {
    const written = record([result], { env: { REVIEW_EXECUTION_FILE: "/nonexistent" } });
    expect(written.adjudicator_calls).toBeNull();
    expect(descriptions(written.process_issues)).toEqual([
      "correctness ran on sonnet at medium, below the Opus medium floor for a mixed diff: small",
    ]);
  });
});
