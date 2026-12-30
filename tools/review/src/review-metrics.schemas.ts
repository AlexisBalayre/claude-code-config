import { z } from "zod";

/**
 * The single source of truth for the automated-review structured-output contract.
 * `reviewSummarySchema` is emitted as JSON Schema by
 * `print-schema.script.ts` and handed to claude-code-action's `--json-schema` at
 * run time; `metricsRecordSchema` is the normalized, sink-agnostic record that
 * `review-metrics.script.ts` writes from that output plus the run context.
 *
 * By design the summary is not a companion to the PR comments, it is the
 * source they are rendered from: `post-review.script.ts` is the only writer, so
 * anything the author must read has to travel through `findingSchema`.
 */

export const REVIEWER_AREAS = [
  "correctness",
  "security",
  "qa",
  "perf",
  "quality",
  "simplicity",
  "requirements",
] as const;

export const reviewerAreaSchema = z.enum(REVIEWER_AREAS);

export const REVIEW_DEPTHS = ["quick", "standard", "deep"] as const;

const tagSchema = z.enum(["important", "nit", "pre-existing"]);
const confidenceSchema = z.enum(["high", "medium"]);

const processComponentSchema = z.enum([
  "correctness",
  "security",
  "qa",
  "perf",
  "quality",
  "simplicity",
  "requirements",
  "consolidator",
  "validator",
  "orchestrator",
  "platform",
]);

const reviewModeSchema = z.enum(["full", "incremental"]);

const impactSchema = z.enum(["low", "medium", "high"]);

const priorImportantSchema = z.object({
  file: z.string().nullable().describe("Repo-relative file path from the prior record."),
  line: z.string().nullable().describe("Line number or range from the prior record."),
  description: z
    .string()
    .nullable()
    .describe("What the prior finding said, copied from the prior record (its finding, or its carried entry), so a later round can still judge it."),
  status: z.enum(["resolved", "unresolved"]).describe("Whether the prior finding is closed: the head fixed it, or the repository owner cut it to an issue or overruled it."),
  resolution: z
    .enum(["fixed", "cut", "overruled"])
    .nullish()
    .describe("How a resolved entry closed. Null when unresolved."),
});

const findingSchema = z.object({
  file: z.string().nullable().describe("Repo-relative file path."),
  line: z.string().nullable().describe("Line number or range."),
  area: reviewerAreaSchema.describe("Reviewer area that raised it."),
  confidence: confidenceSchema,
  tag: tagSchema,
  rule: z
    .string()
    .nullable()
    .describe(
      "What the finding breaks: `<doc> §<section>` when it cites a written rule, else a short kebab-case slug of the defect. Two findings of one problem carry the same value, and those that also share file and lines are merged into one; null when unsure.",
    ),
  description: z
    .string()
    .describe(
      "One-line description of the issue. On nit and pre-existing findings this is the line the author reads in the review body's collapsed sections, so write it for a person, not a trend column.",
    ),
  body: z
    .string()
    .nullable()
    .describe(
      "Markdown the PR author reads: the concern, the rule or code it cites, and a link. Required on important findings, which are the only ones posted; null on nit and pre-existing. Falls back to description when null.",
    ),
  suggestion: z
    .string()
    .nullable()
    .describe(
      "Replacement code for the flagged lines, posted as a committable suggestion block that replaces every line of `line`. Only for a small self-contained fix that resolves the finding entirely; null otherwise.",
    ),
});

// Refuted findings render from description + refutation in a collapsed section,
// never inline and never merged, so the author-facing pair and `rule` would
// only ever be null or unread on them; omitting them keeps them out of the
// model's output.
const refutedFindingSchema = findingSchema.omit({ body: true, suggestion: true, rule: true }).extend({
  refutation: z.string().describe("Why validation refuted the finding, grounded in the code."),
});

const suppressedFindingSchema = priorImportantSchema.pick({ file: true, line: true, description: true });

const processIssueSchema = z.object({
  component: processComponentSchema.describe(
    "The pipeline part that misbehaved; platform covers failures outside any agent.",
  ),
  description: z.string().describe("What went wrong, with specifics that help debugging."),
});

const reviewerTierSchema = z.object({
  area: z.enum([...REVIEWER_AREAS, "validator"]),
  model: z.enum(["sonnet", "opus"]),
  effort: z.enum(["low", "medium", "high"]),
  reason: z.string().describe("One line: what in the diff picked this model and effort."),
});

const diffTypeSchema = z.enum(["docs-only", "tests-only", "mixed"]);

export const reviewSummarySchema = z.object({
  reviewers_spawned: z.array(reviewerAreaSchema).describe("One entry per instance; an area repeats when several ran."),
  reviewers_returned: z
    .array(reviewerAreaSchema)
    .describe(
      "One entry per instance whose report you received and consolidated, by area as in reviewers_spawned. Emit the record only once this equals reviewers_spawned: any shortfall is posted as an incomplete review, never as a clean one.",
    ),
  reviewer_tiers: z
    .array(reviewerTierSchema)
    .optional()
    .describe("One entry per Agent call, the validator included, with the model and effort the call named."),
  diff_type: diffTypeSchema.optional().describe("The invocation's Diff type line; mixed when it has none."),
  review_mode: reviewModeSchema.describe(
    "full reviews the PR diff; incremental reviews the delta since the prior review.",
  ),
  incremental_from_sha: z
    .string()
    .nullable()
    .describe("The SHA the delta ran from, as the Mode line gives it: the prior review's head, or that head replayed onto the merge base after a merge of the base; null on a full review."),
  prior_importants: z
    .array(priorImportantSchema)
    .describe(
      "When the Mode line names a prior record: its important findings and its unresolved, cut or overruled prior_importants entries, checked against the current head; an unresolved entry stays until a round marks it resolved, a cut or overruled one while the owner's comment stands. Empty with no prior record.",
    ),
  findings: z.array(findingSchema).describe("The confirmed findings the run acted on."),
  refuted_findings: z
    .array(refutedFindingSchema)
    .describe("Important findings validation refuted and dropped; sub-important findings are not validated."),
  process_issues: z
    .array(processIssueSchema)
    .describe("Problems in the review process itself, not the code. Empty when it ran clean."),
  confidence_score: z
    .number()
    .nullish()
    .describe(
      "1 to 5, how safe the whole PR is to merge as it stands: 5 safe, 3 merge after the important findings are fixed or, with none, review the risk first, 1 do not merge. Null when no reviewer was spawned.",
    ),
  impact: impactSchema
    .nullish()
    .describe(
      "How much of the product a regression in the whole PR would reach: low for docs, tests, tooling and one screen, medium for one feature or service path, high for auth, billing, data, a shared library or every user. Null when no reviewer was spawned.",
    ),
});

const tokensSchema = z.object({
  input: z.number().int().nullable(),
  output: z.number().int().nullable(),
  cache_read: z.number().int().nullable(),
  cache_creation: z.number().int().nullable(),
  total: z.number().int().nullable(),
});

const permissionDenialSchema = z.object({
  tool: z.string(),
  input: z.string().describe("The denied call's command (Bash) or its JSON input, cut to 200 characters."),
});

const modelUsageSchema = z.object({
  model: z.string(),
  input: z.number().int().nullable(),
  output: z.number().int().nullable(),
  cache_read: z.number().int().nullable(),
  cache_creation: z.number().int().nullable(),
  cost_usd: z.number().nullable(),
});

export const metricsRecordSchema = z.object({
  schema_version: z.number().int(),
  timestamp: z.string(),
  repository: z.string().nullable(),
  run_id: z.string().nullable(),
  run_url: z.string().nullable(),
  actor: z.string().nullable(),
  commit_sha: z.string().nullable(),
  base_ref: z.string().nullable().describe("The base branch the round's diff was computed against; null when the poster recorded none."),
  source: z.literal("pr"),
  pr_number: z.number().int().nullable(),
  action: z.literal("review"),
  reviewers_spawned: z.array(reviewerAreaSchema),
  reviewers_returned: z.array(reviewerAreaSchema),
  reviewers_skipped: z.array(reviewerAreaSchema).describe("Derived: the reviewer areas absent from reviewers_spawned."),
  reviewer_tiers: z.array(reviewerTierSchema).nullable(),
  diff_type: diffTypeSchema.nullable().describe("The preflight's, not the model's echo; null when it could not size the diff."),
  adjudicator_calls: z
    .number()
    .int()
    .nullable()
    .describe("The orchestrator's review-adjudicator calls that did not fail, counted from the execution log; null without a readable one."),
  review_mode: reviewModeSchema,
  incremental_from_sha: z.string().nullable(),
  review_depth: z
    .enum(REVIEW_DEPTHS)
    .describe("The depth a `@claude review` comment asked for; standard on every other trigger."),
  review_areas: z
    .array(reviewerAreaSchema)
    .describe(
      "The areas a `@claude review` comment restricted the review to; empty when the orchestrator gated them. A quick or area-restricted record is a partial review, which the preflight never takes as the prior.",
    ),
  prior_importants: z.array(priorImportantSchema).nullable(),
  findings: z.array(findingSchema).nullable(),
  refuted_findings: z.array(refutedFindingSchema).nullable(),
  confidence_score: z
    .number()
    .int()
    .nullable()
    .describe("The score the summary comment shows, capped at 3 under a blocking finding; null when the round judged none."),
  impact: impactSchema.nullable(),
  suppressed_findings: z
    .array(suppressedFindingSchema)
    .nullable()
    .describe(
      "Importants a listed login's 👎 had ruled false positives, so this round took them out of findings and prior_importants; null when it took none.",
    ),
  process_issues: z.array(processIssueSchema).nullable(),
  comments_posted_actual: z
    .number()
    .int()
    .nullable()
    .describe("What the poster wrote, counted from GitHub's response to its own call."),
  is_error: z.boolean(),
  incomplete_reason: z
    .string()
    .nullable()
    .describe(
      "Why the round is no verdict on the diff: the review step did not succeed, it left no structured output that matches the schema, a full review spawned no reviewer, a spawned reviewer never returned, or no read of the PR's title and body is known to have succeeded. It also sets is_error; null when the record is a verdict.",
    ),
  cost_usd: z.number().nullable(),
  duration_ms: z.number().int().nullable(),
  num_turns: z.number().int().nullable(),
  tokens: tokensSchema
    .nullable()
    .describe("The orchestrator's own turns only: subagent tokens are counted in model_usage, not here."),
  model_usage: z
    .array(modelUsageSchema)
    .nullable()
    .describe(
      "The whole run, orchestrator and every subagent, split by model; each entry's cost_usd is its share of cost_usd.",
    ),
  permission_denials: z
    .array(permissionDenialSchema)
    .nullable()
    .describe(
      "Tool calls the run's permission rules refused, as the result reports them; null when the result carries no list.",
    ),
});

/**
 * A listed login's 👎 on a finding of a closed PR, one per comment, as
 * `dislikes/<comment_id>.json` on `ci/review-metrics`. Not a run record, and not under
 * `records/`, which the preflight reads as earlier rounds.
 */
export const dislikeRecordSchema = z.object({
  schema_version: z.literal(1),
  timestamp: z.string(),
  repository: z.string(),
  pr_number: z.number().int(),
  pr_state: z.enum(["CLOSED", "MERGED"]),
  pr_closed_at: z.string().nullable(),
  comment_id: z.number().int(),
  comment_url: z.string(),
  file: z.string(),
  finding_id: z.string(),
  // The reviewer that raised it, from the PR's run records; null when they name none or more than one.
  area: reviewerAreaSchema.nullable(),
  fingerprint: z.string().nullable(),
  // The comment as posted, marker line aside, cut to 2000 characters.
  // `text` and `file` are untrusted: the text quotes the PR, and its author chose the path.
  text: z.string(),
  disliked_by: z.array(z.object({ login: z.string(), at: z.string() })),
});

/** The poster's hand-off to the metrics step, written as `posted.json`. */
export const postedRecordSchema = z.object({
  comments_posted: z.number().int(),
  base_ref: z.string().optional(),
  // With the owner's cuts carried: the record takes it over the model's list.
  prior_importants: z.array(priorImportantSchema).optional(),
  // Only with REVIEW_DISLIKE_LOGINS set: the findings as posted, duplicates merged, so a
  // duplicate worded otherwise is not carried into the next round, and those a 👎 took out.
  findings: z.array(findingSchema).optional(),
  suppressed_findings: z.array(suppressedFindingSchema).optional(),
  confidence_score: z.number().int().optional(),
  impact: impactSchema.optional(),
});

export type ReviewerArea = z.infer<typeof reviewerAreaSchema>;
export type ReviewDepth = (typeof REVIEW_DEPTHS)[number];
export type Finding = z.infer<typeof findingSchema>;
export type RefutedFinding = z.infer<typeof refutedFindingSchema>;
export type ReviewSummary = z.infer<typeof reviewSummarySchema>;
export type SuppressedFinding = z.infer<typeof suppressedFindingSchema>;
export type ProcessIssue = z.infer<typeof processIssueSchema>;
export type MetricsRecord = z.infer<typeof metricsRecordSchema>;
export type Tokens = z.infer<typeof tokensSchema>;
export type ModelUsage = z.infer<typeof modelUsageSchema>;
export type PermissionDenial = z.infer<typeof permissionDenialSchema>;
