import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { changedLine } from "@src/preflight.utils";
import { incompleteReason, noVerdictReason, pipelineIssues } from "@src/review-completeness.utils";
import type { ReviewSummary } from "@src/review-metrics.schemas";
import { describe, expect, it } from "vitest";

function summary(overrides: Partial<ReviewSummary> = {}): ReviewSummary {
  return {
    reviewers_spawned: ["correctness", "correctness", "quality"],
    reviewers_returned: ["correctness", "correctness", "quality"],
    review_mode: "full",
    incremental_from_sha: null,
    prior_importants: [],
    findings: [],
    refuted_findings: [],
    process_issues: [],
    ...overrides,
  };
}

// Verbatim from a real run that was posted as "No issues found".
const HOLLOW_ADMISSION =
  "The harness forced the structured output while all four reviewers (correctness, context, conventions, docs) were still running in the background. None had returned, so this record has no findings.";

describe("incompleteReason", () => {
  it("passes a round every spawned reviewer returned from", () => {
    expect(incompleteReason(summary())).toBeNull();
  });

  it("counts the reviewers that never returned", () => {
    expect(incompleteReason(summary({ reviewers_returned: [] }))).toBe(
      "Review incomplete: 0 of 3 reviewers returned; re-run",
    );
    expect(incompleteReason(summary({ reviewers_returned: ["correctness", "quality"] }))).toBe(
      "Review incomplete: 2 of 3 reviewers returned; re-run",
    );
  });

  it("believes the orchestrator's admission over a full count", () => {
    const reason = incompleteReason(
      summary({ process_issues: [{ component: "orchestrator", description: HOLLOW_ADMISSION }] }),
    );
    expect(reason).toBe("Review incomplete: the orchestrator reports reviewers that never returned; re-run");
  });

  it.each([
    "The harness demanded structured output before any of the five spawned reviewers returned: two correctness instances (core; tooling), plus maintainability (opus), conventions and docs.",
    "INCOMPLETE REVIEW, NOT A CLEAN ONE: the harness required structured output while all 10 reviewer instances were still running (3 correctness, 2 security, 2 maintainability on opus, conventions, docs, context).",
  ])("reads the other recorded admissions: %s", (description) => {
    expect(incompleteReason(summary({ process_issues: [{ component: "orchestrator", description }] }))).not.toBeNull();
  });

  it.each([
    "Security and context reviewers were deliberately skipped: the change is eval tooling plus three docs, and touches no trust boundary or spec/protocol/infra surface.",
    "review-quality was not spawned. The spec, protocol and infra surface of the change is limited to one data-only migration and its journal entry, and correctness was briefed to cover migration safety and the rollout window.",
  ])("ignores orchestrator notes that are not an admission: %s", (description) => {
    expect(incompleteReason(summary({ process_issues: [{ component: "orchestrator", description }] }))).toBeNull();
  });

  it("ignores an admission on a record whose reviewers demonstrably reported", () => {
    // From a complete review that carried findings.
    const superseded =
      "A Stop hook forced the StructuredOutput call before any of the eight spawned reviewers had returned, so an empty, inaccurate record was emitted mid-run (reported zero findings and characterised the PR as unreviewed). All eight reviewers and all four validators subsequently completed normally and this record supersedes that one.";
    const reported = summary({
      process_issues: [{ component: "orchestrator", description: superseded }],
      findings: [
        {
          file: "src/a.ts",
          line: "10",
          area: "correctness",
          confidence: "high",
          tag: "nit",
          rule: null,
          description: "a nit",
          body: null,
          suggestion: null,
        },
      ],
    });
    expect(incompleteReason(reported)).toBeNull();
  });

  it("reads only the orchestrator's own notes", () => {
    expect(
      incompleteReason(summary({ process_issues: [{ component: "correctness", description: HOLLOW_ADMISSION }] })),
    ).toBeNull();
  });
});

describe("noVerdictReason", () => {
  it("passes a finished round", () => {
    expect(noVerdictReason(summary(), "success")).toBeNull();
  });

  it("calls a full review that spawned no reviewer not reviewed, though 0 of 0 is no shortfall", () => {
    expect(noVerdictReason(summary({ reviewers_spawned: [], reviewers_returned: [] }), "success")).toBe(
      "Not reviewed: no reviewer was spawned; re-run",
    );
  });

  it("passes an incremental round that spawned no reviewer, whose delta can hold nothing to review", () => {
    const round = summary({
      reviewers_spawned: [],
      reviewers_returned: [],
      review_mode: "incremental",
      incremental_from_sha: "abcdef0123456789",
    });
    expect(noVerdictReason(round, "success")).toBeNull();
  });

  it("names a step that did not succeed, whatever it left behind", () => {
    expect(noVerdictReason(summary(), "cancelled")).toBe(
      "Not reviewed: the review step's outcome was cancelled; re-run",
    );
  });

  const executionFile = (content: string) => {
    const path = join(mkdtempSync(join(tmpdir(), "execution-")), "execution.json");
    writeFileSync(path, content);
    return path;
  };
  const limit = (status: string, resetsAt?: number) => ({
    type: "rate_limit_event",
    rate_limit_info: { status, resetsAt },
  });
  const failed = "Not reviewed: the review step's outcome was failure; re-run";

  it("names the reset time of the last limit that rejected a failed run", () => {
    const log = JSON.stringify([limit("rejected", 0), { type: "result" }, limit("rejected", 1_797_181_200)]);
    expect(noVerdictReason(null, "failure", executionFile(log))).toBe(
      "Not reviewed: usage limit reached, resets 2026-12-13 17:00 UTC; re-run",
    );
  });

  it.each([
    ["a limit that only warned", JSON.stringify([limit("allowed_warning", 1_797_181_200)])],
    ["a rejection with no reset time", JSON.stringify([limit("rejected")])],
    ["a reset time no date holds", JSON.stringify([limit("rejected", 1e20)])],
    ["a log that is not JSON", "not json"],
    ["a rejection on another message type", JSON.stringify([{ ...limit("rejected", 1_797_181_200), type: "assistant" }])],
  ])("keeps the step's reason for %s", (_label, content) => {
    expect(noVerdictReason(null, "failure", executionFile(content))).toBe(failed);
  });

  it("keeps the step's reason when the log is missing or not passed", () => {
    expect(noVerdictReason(null, "failure", "/nowhere/execution.json")).toBe(failed);
    expect(noVerdictReason(null, "failure", "")).toBe(failed);
  });

  it("ignores the limit on a step that succeeded", () => {
    const log = JSON.stringify([limit("rejected", 1_797_181_200)]);
    expect(noVerdictReason(summary(), "success", executionFile(log))).toBeNull();
  });

  it("calls a round with no structured output not reviewed", () => {
    expect(noVerdictReason(null, "success")).toBe(
      "Not reviewed: the run left no structured output that matches the schema; re-run",
    );
  });
});

describe("pipelineIssues", () => {
  type Tier = NonNullable<ReviewSummary["reviewer_tiers"]>[number];
  const tier = (area: Tier["area"], model: Tier["model"], effort: Tier["effort"]): Tier => ({
    area,
    model,
    effort,
    reason: "r",
  });
  const atFloor = [tier("correctness", "opus", "medium"), tier("security", "opus", "high"), tier("qa", "sonnet", "low")];
  const round = (overrides: Partial<ReviewSummary> = {}) =>
    summary({
      reviewers_spawned: ["correctness", "security", "qa"],
      reviewers_returned: ["correctness", "security", "qa"],
      reviewer_tiers: [...atFloor, tier("validator", "sonnet", "medium")],
      ...overrides,
    });
  const said = (...args: Parameters<typeof pipelineIssues>) => pipelineIssues(...args).map((i) => i.description);
  const important = {
    file: "a.ts",
    line: "1",
    area: "correctness" as const,
    confidence: "high" as const,
    tag: "important" as const,
    rule: null,
    description: "d",
    body: null,
    suggestion: null,
  };

  const smallLine = changedLine(10, 1);

  it("lists nothing for a round at the floor", () => {
    expect(pipelineIssues(round({ diff_type: "mixed" }), "mixed", 0, smallLine)).toEqual([]);
  });

  it.each([
    ["mixed", ""],
    ["", ""],
    ["mixed", "Changed lines: unknown"],
  ])("names the missing size for correctness at medium, diff type %j and line %j", (diffType, line) => {
    expect(said(round(), diffType, null, line)).toEqual([
      "no readable `Changed lines:` line, so correctness at medium could not be checked against the small-change floor",
    ]);
  });

  it("asks no size of correctness at high", () => {
    const high = [tier("correctness", "opus", "high"), tier("security", "opus", "high"), tier("qa", "opus", "medium")];
    expect(said(round({ reviewer_tiers: high }), "mixed", null)).toEqual([]);
  });

  it.each(["docs-only", "tests-only"])("asks no size on a %s diff", (diffType) => {
    expect(said(round(), diffType, null)).toEqual([]);
  });

  it.each([
    ["correctness", "sonnet", "high", "Opus medium"],
    ["correctness", "opus", "low", "Opus medium"],
    ["security", "sonnet", "high", "Opus high"],
    ["security", "opus", "medium", "Opus high"],
  ] as const)("lists %s on %s at %s", (area, model, effort, floor) => {
    const tiers = atFloor.map((entry) => (entry.area === area ? tier(area, model, effort) : entry));
    expect(pipelineIssues(round({ reviewer_tiers: tiers }), "mixed", null, smallLine)).toEqual([
      {
        component: "orchestrator",
        description: `${area} ran on ${model} at ${effort}, below the ${floor} floor for a mixed diff: r`,
      },
    ]);
  });

  it.each([
    [100, 2],
    [0, 0],
  ])("lists nothing for correctness at medium on %i lines across %i files", (lines, files) => {
    expect(pipelineIssues(round(), "mixed", null, changedLine(lines, files))).toEqual([]);
  });

  it.each([
    [101, 2],
    [100, 3],
  ])("lists correctness at medium on %i lines across %i files", (lines, files) => {
    expect(said(round(), "mixed", null, changedLine(lines, files))).toEqual([
      "correctness ran on opus at medium, below the Opus high floor for a mixed diff: r",
    ]);
  });

  it("holds every instance of an area to the floor", () => {
    const two = round({
      reviewers_spawned: ["correctness", "correctness"],
      reviewers_returned: ["correctness", "correctness"],
      reviewer_tiers: [tier("correctness", "opus", "high"), tier("correctness", "sonnet", "high")],
    });
    expect(said(two, "mixed", null)).toHaveLength(1);
  });

  const lowered = atFloor.map((entry) => ({ ...entry, model: "sonnet" as const, effort: "low" as const }));

  it.each(["docs-only", "tests-only"] as const)("lifts the floor on a %s diff", (diffType) => {
    expect(said(round({ reviewer_tiers: lowered, diff_type: diffType }), diffType, null)).toEqual([]);
  });

  it("takes the preflight's diff type over the model's, and mixed with none", () => {
    expect(said(round({ reviewer_tiers: lowered, diff_type: "docs-only" }), "", null)).toEqual([
      "diff_type says docs-only where the preflight's Diff type line said mixed",
      expect.stringContaining("correctness ran on sonnet at low"),
      expect.stringContaining("security ran on sonnet at low"),
    ]);
  });

  it("lists a round with no tier list, or one that does not match the roster", () => {
    expect(said(round({ reviewer_tiers: undefined }), "mixed", null)).toEqual(["reviewer_tiers is missing"]);
    expect(said(round({ reviewer_tiers: atFloor.slice(0, 2) }), "mixed", null, smallLine)).toEqual([
      "reviewer_tiers lists [correctness,security] where reviewers_spawned lists [correctness,qa,security]",
    ]);
  });

  it("asks nothing of a round that spawned no reviewer", () => {
    const none = summary({ reviewers_spawned: [], reviewers_returned: [], review_mode: "incremental" });
    expect(pipelineIssues(none, "mixed", 0)).toEqual([]);
  });

  it("counts the importants no adjudicator call preceded, the refuted ones too", () => {
    const { body: _body, suggestion: _suggestion, rule: _rule, ...refuted } = important;
    const found = round({
      findings: [important, { ...important, tag: "nit" }],
      refuted_findings: [{ ...refuted, refutation: "no" }],
    });
    expect(said(found, "mixed", 0, smallLine)).toEqual([
      "no adjudicator call returned before consolidating 2 important finding(s)",
    ]);
    expect(said(found, "mixed", 1, smallLine)).toEqual([]);
    expect(said(found, "mixed", null, smallLine)).toEqual([]);
  });
});
