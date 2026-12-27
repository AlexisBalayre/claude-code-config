import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { parseReviewRequest } from "./preflight.utils";
import { mergeDuplicateFindings } from "./review-body.utils";
import { noVerdictReason, pipelineIssues, verdictText } from "./review-completeness.utils";
import {
  type MetricsRecord,
  type ModelUsage,
  metricsRecordSchema,
  type PermissionDenial,
  postedRecordSchema,
  REVIEWER_AREAS,
  type ReviewSummary,
  reviewSummarySchema,
  type Tokens,
} from "./review-metrics.schemas";

/**
 * Builds the normalized review-metrics record from a CI review run:
 * the model's structured output, the action's execution log, the poster's
 * hand-off, and the GitHub run context. Writes it as a JSON artifact and a
 * job-summary table. Every external input degrades to null on absence rather
 * than failing the step, so a broken run still produces a record that says it
 * broke.
 */

// Bump whenever the record's meaning changes (a field added or repurposed, a
// pipeline change that alters what a field measures): the retro partitions
// trends by schema_version, so a silent semantic change poisons its baselines.
const SCHEMA_VERSION = 19;

function warn(message: string): void {
  process.stdout.write(`::warning::${message}\n`);
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asInt(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? Math.trunc(value) : null;
}

function asNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function parseSummary(raw: string): ReviewSummary | null {
  if (!raw.trim()) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    warn("structured output was not valid JSON; recording it as absent");
    return null;
  }
  const result = reviewSummarySchema.safeParse(parsed);
  if (!result.success) {
    warn(`structured output did not match the schema: ${result.error.message}`);
    return null;
  }
  return { ...result.data, findings: mergeDuplicateFindings(result.data.findings) };
}

interface PlatformMetrics {
  is_error: boolean;
  cost_usd: number | null;
  duration_ms: number | null;
  num_turns: number | null;
  tokens: Tokens | null;
  model_usage: ModelUsage[] | null;
  permission_denials: PermissionDenial[] | null;
  adjudicator_calls: number | null;
}

const EMPTY_PLATFORM: PlatformMetrics = {
  is_error: false,
  cost_usd: null,
  duration_ms: null,
  num_turns: null,
  tokens: null,
  model_usage: null,
  permission_denials: null,
  adjudicator_calls: null,
};

function findResultEntry(parsed: unknown): Record<string, unknown> | null {
  const entries = Array.isArray(parsed) ? parsed : [parsed];
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = asRecord(entries[i]);
    if (entry && (entry.type === "result" || "total_cost_usd" in entry)) {
      return entry;
    }
  }
  return null;
}

// One `tool_use` block per call, repeated across the lines of one message, so
// counted by id; a subagent's own calls carry its parent's tool use id. A call
// answered with `is_error` failed; one that died partway yet returned text counts.
function adjudicatorCalls(parsed: unknown): number {
  const calls = new Set<unknown>();
  const failed = new Set<unknown>();
  for (const raw of Array.isArray(parsed) ? parsed : [parsed]) {
    const entry = asRecord(raw);
    const content = asRecord(entry?.message)?.content;
    for (const item of Array.isArray(content) ? content : []) {
      const block = asRecord(item);
      if (block?.type === "tool_result" && block.is_error === true) failed.add(block.tool_use_id);
      if (entry?.type !== "assistant" || entry.parent_tool_use_id) continue;
      if (block?.type !== "tool_use" || block.name !== "Agent") continue;
      if (asRecord(block.input)?.subagent_type === "review:review-adjudicator") calls.add(block.id);
    }
  }
  return [...calls].filter((id) => !failed.has(id)).length;
}

function tokensFromUsage(usage: Record<string, unknown> | null): Tokens | null {
  if (!usage) return null;
  const input = asInt(usage.input_tokens);
  const output = asInt(usage.output_tokens);
  const cacheRead = asInt(usage.cache_read_input_tokens);
  const cacheCreation = asInt(usage.cache_creation_input_tokens);
  const parts = [input, output, cacheRead, cacheCreation].filter((n): n is number => n !== null);
  return {
    input,
    output,
    cache_read: cacheRead,
    cache_creation: cacheCreation,
    total: parts.length ? parts.reduce((a, b) => a + b, 0) : null,
  };
}

function platformMetrics(executionFile: string | undefined): PlatformMetrics {
  if (!executionFile || !existsSync(executionFile)) {
    warn("execution file not found; platform metrics unknown");
    return EMPTY_PLATFORM;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(readFileSync(executionFile, "utf8"));
  } catch {
    warn("execution file was not valid JSON; platform metrics unknown");
    return EMPTY_PLATFORM;
  }
  const result = findResultEntry(parsed);
  if (!result) {
    warn("no result entry in execution file; platform metrics unknown");
    return EMPTY_PLATFORM;
  }
  const byModel = asRecord(result.modelUsage);
  return {
    is_error: result.is_error === true || result.subtype === "error",
    cost_usd: asNumber(result.total_cost_usd),
    duration_ms: asInt(result.duration_ms),
    num_turns: asInt(result.num_turns),
    tokens: tokensFromUsage(asRecord(result.usage)),
    model_usage: byModel
      ? Object.entries(byModel).map(([model, raw]) => {
          const usage = asRecord(raw);
          return {
            model,
            input: asInt(usage?.inputTokens),
            output: asInt(usage?.outputTokens),
            cache_read: asInt(usage?.cacheReadInputTokens),
            cache_creation: asInt(usage?.cacheCreationInputTokens),
            cost_usd: asNumber(usage?.costUSD),
          };
        })
      : null,
    permission_denials: Array.isArray(result.permission_denials)
      ? result.permission_denials.map((raw) => {
          const denial = asRecord(raw);
          const input = asRecord(denial?.tool_input);
          const text = typeof input?.command === "string" ? input.command : JSON.stringify(input ?? {});
          return {
            tool: typeof denial?.tool_name === "string" ? denial.tool_name : "unknown",
            // The record is published on a branch, and a denied Write would
            // otherwise carry a whole file into it.
            input: text.slice(0, 200),
          };
        })
      : null,
    adjudicator_calls: adjudicatorCalls(parsed),
  };
}

/**
 * The poster's hand-off for this round, rather than a query over the PR's
 * comments. The poster is the only writer and counts GitHub's response to its
 * own call, so there is no self-report to distrust nor a window of foreign
 * comments to filter out.
 */
function postedRecord(path: string | undefined): ReturnType<typeof postedRecordSchema.parse> | null {
  if (!path || !existsSync(path)) {
    warn("no posted.json; comment count unknown");
    return null;
  }
  try {
    const result = postedRecordSchema.safeParse(JSON.parse(readFileSync(path, "utf8")));
    if (result.success) return result.data;
    warn(`posted.json did not match the schema: ${result.error.message}`);
  } catch {
    warn("posted.json was not valid JSON");
  }
  return null;
}

function reviewersSkipped(spawned: ReviewSummary["reviewers_spawned"]) {
  const seen = new Set(spawned);
  return REVIEWER_AREAS.filter((area) => !seen.has(area));
}

function summaryTable(record: MetricsRecord): string {
  const findings = record.findings ?? [];
  const byArea = new Map<string, number>();
  for (const f of findings) byArea.set(f.area, (byArea.get(f.area) ?? 0) + 1);
  const areas =
    [...byArea.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([area, count]) => `${area}: ${count}`)
      .join(", ") || "-";
  const posted = record.comments_posted_actual === null ? "-" : String(record.comments_posted_actual);
  const mode =
    record.review_mode === "incremental"
      ? `incremental (from ${record.incremental_from_sha?.slice(0, 7) ?? "?"})`
      : record.review_mode;
  const rows: [string, string | number][] = [
    ["Mode", mode],
    ["Depth", record.review_depth],
    ["Areas", record.review_areas.join(", ") || "gated"],
    ["Reviewers returned", `${record.reviewers_returned.length} of ${record.reviewers_spawned.length}`],
    ["Findings", findings.length],
    ["Refuted (validation)", (record.refuted_findings ?? []).length],
    ["Process issues", (record.process_issues ?? []).length],
    ["By area", areas],
    ["Comments posted", posted],
    ["Cost (USD est.)", record.cost_usd === null ? "-" : record.cost_usd.toFixed(4)],
    ...(record.model_usage ?? []).map((m): [string, string] => [
      `Cost: ${m.model}`,
      m.cost_usd === null ? "-" : m.cost_usd.toFixed(4),
    ]),
    ["Tokens (orchestrator)", record.tokens?.total ?? "-"],
    ["Permission denials", record.permission_denials?.length ?? "-"],
    ["Diff type", record.diff_type ?? "-"],
    ["Adjudicator calls", record.adjudicator_calls ?? "-"],
    ["Turns", record.num_turns ?? "-"],
    ["Errored", String(record.is_error)],
  ];
  return [
    "## Review metrics",
    "",
    "| Metric | Value |",
    "| --- | --- |",
    ...rows.map(([label, value]) => `| ${label} | ${value} |`),
    "",
  ].join("\n");
}

function main(): void {
  const env = process.env;
  const repository = env.GITHUB_REPOSITORY ?? null;
  const runId = env.GITHUB_RUN_ID ?? null;
  const prRaw = env.REVIEW_PR_NUMBER ?? "";
  const prNumber = /^\d+$/.test(prRaw) ? Number.parseInt(prRaw, 10) : null;
  const commitSha = env.REVIEW_COMMIT_SHA ?? env.GITHUB_SHA ?? null;

  // Parsed whatever the step outcome, unlike the poster, which discards a failed
  // step's output: the record keeps what that step reported for the retro.
  const summary = parseSummary(verdictText(env.REVIEW_VERDICT_FILE));
  const posted = postedRecord(env.REVIEW_POSTED_INPUT);
  const platform = platformMetrics(env.REVIEW_EXECUTION_FILE);
  const request = parseReviewRequest(env.REVIEW_COMMENT ?? "");

  // A failed action step often produces no execution log, so its result cannot
  // report the error; the step outcome folds in through `noVerdictReason`. The
  // record is errored, not clean, so the preflight never takes this head as
  // reviewed: neither skipping its re-run as a duplicate nor diffing the next
  // one from it.
  const incomplete = noVerdictReason(summary, env.REVIEW_STEP_OUTCOME ?? "", env.REVIEW_EXECUTION_FILE);
  if (incomplete) warn(`${incomplete}; marking the record errored`);

  const diffType = env.REVIEW_DIFF_TYPE ?? "";
  const sizeLine = env.REVIEW_CHANGED_LINE;
  const pipeline = summary ? pipelineIssues(summary, diffType, platform.adjudicator_calls, sizeLine) : [];

  const record: MetricsRecord = {
    schema_version: SCHEMA_VERSION,
    timestamp: new Date().toISOString(),
    repository,
    run_id: runId,
    run_url: repository && runId ? `https://github.com/${repository}/actions/runs/${runId}` : null,
    actor: env.GITHUB_ACTOR ?? null,
    commit_sha: commitSha,
    base_ref: posted?.base_ref ?? null,
    source: "pr",
    pr_number: prNumber,
    action: "review",
    reviewers_spawned: summary?.reviewers_spawned ?? [],
    reviewers_returned: summary?.reviewers_returned ?? [],
    reviewers_skipped: summary ? reviewersSkipped(summary.reviewers_spawned) : [],
    reviewer_tiers: summary?.reviewer_tiers ?? null,
    diff_type: metricsRecordSchema.shape.diff_type.catch(null).parse(diffType),
    adjudicator_calls: platform.adjudicator_calls,
    // A summary-less (errored) run defaults to "full": mode is unknowable without
    // the orchestrator's report, and full is the population errored runs belong in.
    review_mode: summary?.review_mode ?? "full",
    incremental_from_sha: summary?.incremental_from_sha ?? null,
    review_depth: request.depth,
    review_areas: request.areas,
    prior_importants: posted?.prior_importants ?? summary?.prior_importants ?? null,
    findings: posted?.findings ?? summary?.findings ?? null,
    refuted_findings: summary?.refuted_findings ?? null,
    suppressed_findings: posted?.suppressed_findings ?? null,
    confidence_score: posted?.confidence_score ?? null,
    impact: posted?.impact ?? null,
    process_issues: summary ? [...summary.process_issues, ...pipeline] : null,
    comments_posted_actual: posted?.comments_posted ?? null,
    is_error: platform.is_error || incomplete !== null,
    incomplete_reason: incomplete,
    cost_usd: platform.cost_usd,
    duration_ms: platform.duration_ms,
    num_turns: platform.num_turns,
    tokens: platform.tokens,
    model_usage: platform.model_usage,
    permission_denials: platform.permission_denials,
  };

  const validated = metricsRecordSchema.parse(record);
  const serialized = `${JSON.stringify(validated, null, 2)}\n`;

  const output = env.REVIEW_METRICS_OUTPUT ?? "review-metrics.json";
  writeFileSync(output, serialized);
  process.stdout.write(serialized);

  if (env.GITHUB_STEP_SUMMARY) {
    appendFileSync(env.GITHUB_STEP_SUMMARY, summaryTable(validated));
  }
}

main();
