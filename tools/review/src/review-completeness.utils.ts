import { readFileSync } from "node:fs";
import { z } from "zod";
import { changedSize } from "./preflight.utils";
import type { ProcessIssue, ReviewSummary } from "./review-metrics.schemas";

/**
 * Whether a round's record covers every reviewer it spawned. A reviewer spawned
 * in the background reports in a later turn, and an orchestrator that ends its
 * turn first hands the `--json-schema` harness a record with no findings in it:
 * rendered as it stands, that is a clean bill for a diff nobody reviewed, and
 * the preflight then takes its head as reviewed.
 */

// Tuned on real records: it matches the orchestrator notes of empty records
// whose reviewers never returned, and of complete reviews recounting an earlier
// premature emission that the final record superseded, and no others.
const UNRETURNED_REVIEWERS =
  /(?:\bnone|\bnever|\bnot|n't)(?:\s+(?:had|have|has|yet|all|any|of them|been))*\s+returned\b|\bbefore\b[^.;:,]{0,60}\breturned\b|\bstill (?:running|in flight|outstanding)\b/i;

/** The model job's verdict, as its artifact holds it; empty when there is none to read. */
export function verdictText(file: string | undefined): string {
  if (!file) return "";
  try {
    return readFileSync(file, "utf8");
  } catch {
    return "";
  }
}

/** The verdict the poster posts and the record keeps in place of a review, or null when every reviewer returned. */
export function incompleteReason(summary: ReviewSummary): string | null {
  const spawned = summary.reviewers_spawned.length;
  const returned = summary.reviewers_returned.length;
  if (returned < spawned) return `Review incomplete: ${returned} of ${spawned} reviewers returned; re-run`;
  // The count is the orchestrator's own claim, so on an empty record its
  // admission that reviewers were still out outranks it. A record holding
  // findings proves reports came back, which is what separates a superseded
  // premature emission from a hollow record.
  const empty = summary.findings.length === 0 && summary.refuted_findings.length === 0;
  const admitted = summary.process_issues.some(
    (issue) => issue.component === "orchestrator" && UNRETURNED_REVIEWERS.test(issue.description),
  );
  return empty && admitted ? "Review incomplete: the orchestrator reports reviewers that never returned; re-run" : null;
}

/** The action's execution log, or null when it is absent, unreadable or not a list of messages. */
export function executionLog(file: string | undefined): unknown[] | null {
  if (!file) return null;
  try {
    return z.array(z.unknown()).parse(JSON.parse(readFileSync(file, "utf8")));
  } catch {
    return null;
  }
}

// The SDK's event for a run stopped by a usage limit; `resetsAt` is epoch seconds.
const rejectedLimitSchema = z.object({
  type: z.literal("rate_limit_event"),
  rate_limit_info: z.object({ status: z.literal("rejected"), resetsAt: z.number() }),
});

/** The verdict naming when the limit resets, or null when the execution log is absent, unreadable or names none. */
function usageLimitReason(executionFile: string | undefined): string | null {
  const messages = executionLog(executionFile) ?? [];
  const rejected = messages.map((message) => rejectedLimitSchema.safeParse(message)).findLast((hit) => hit.success);
  if (!rejected?.success) return null;
  const at = new Date(rejected.data.rate_limit_info.resetsAt * 1000);
  // An out-of-range time names no reset, and `toISOString` would throw on it.
  if (Number.isNaN(at.getTime())) return null;
  const reset = at.toISOString();
  return `Not reviewed: usage limit reached, resets ${reset.slice(0, 10)} ${reset.slice(11, 16)} UTC; re-run`;
}

// A subagent's messages carry its parent's tool use id; the orchestrator's carry none.
const messageSchema = z.object({
  parent_tool_use_id: z.string().nullish(),
  message: z.object({ content: z.array(z.unknown()) }),
});
const bashCallSchema = z.object({
  type: z.literal("tool_use"),
  id: z.string(),
  name: z.literal("Bash"),
  input: z.object({ command: z.string() }),
});
const toolResultSchema = z.object({
  type: z.literal("tool_result"),
  tool_use_id: z.string(),
  is_error: z.boolean().nullish(),
});

// Shell text that holds no operator, matched left to right: an escape, a quoted string, a comment.
const INERT = /\\.|'[^']*'|"(?:\\.|[^"\\])*"|(?<![^\s;&|()])#.*/g;

/** A command's parts, each marked when a successful call proves it succeeded: the last, and one only `&&` follows. */
function commandParts(command: string): { part: string; proven: boolean }[] {
  const flat = command.replace(/\\\n/g, " ");
  // Masked at its own length, so the offsets still cut `flat`; a comment reads as blank.
  const masked = flat
    .replace(INERT, (text) => (text.startsWith("#") ? " " : "_").repeat(text.length))
    .replace(/[\s;]+$/, "");
  // `&&`, `||`, `|` and `&` take the newlines after them. A `&` beside `<`, `>` or `|` redirects or pipes.
  const separators = [...masked.matchAll(/(&&|\|\||\||(?<![<>|])&(?!>))\s*|[;\n]/g)];
  const starts = [0, ...separators.map((separator) => separator.index + separator[0].length)];
  return starts.map((start, i) => ({
    part: flat.slice(start, separators[i]?.index),
    proven: separators.slice(i).every((separator) => separator[1] === "&&"),
  }));
}

/** Whether a command reads the PR's title or body: a `gh pr view` naming them, or naming no fields at all. */
function readsTitleOrBody(command: string): boolean {
  if (!/^\s*gh pr view\b/.test(command)) return false;
  const fields = /--json[\s=]+["']?([\w,]+)/.exec(command)?.[1].split(",");
  return !fields || fields.includes("title") || fields.includes("body");
}

/**
 * The verdict for a round whose orchestrator tried to read the PR's title and
 * body and never could, as when the sandbox refuses the API: it then reviews
 * with the commit messages for intent. Read from the execution log, so it does
 * not rest on the model saying so. A chained call reports its last command's
 * status, so a read that a `;` follows proves nothing. Null without a log, or
 * without such a read.
 */
function unreadPrReason(executionFile: string | undefined): string | null {
  // By tool use id: whether that call's success would prove its read.
  const reads = new Map<string, boolean>();
  const succeeded = new Set<string>();
  for (const raw of executionLog(executionFile) ?? []) {
    const entry = messageSchema.safeParse(raw);
    if (!entry.success) continue;
    for (const block of entry.data.message.content) {
      const result = toolResultSchema.safeParse(block);
      if (result.success && !result.data.is_error) succeeded.add(result.data.tool_use_id);
      const call = bashCallSchema.safeParse(block);
      if (!call.success || entry.data.parent_tool_use_id) continue;
      const parts = commandParts(call.data.input.command).filter(({ part }) => readsTitleOrBody(part));
      if (parts.length > 0) reads.set(call.data.id, parts.some(({ proven }) => proven));
    }
  }
  return reads.size > 0 && ![...reads].some(([id, proves]) => proves && succeeded.has(id))
    ? "Review incomplete: `gh pr view` could not read the PR's title and body; re-run"
    : null;
}

/**
 * Why a round is no verdict on the diff, or null when it is one: a review step
 * that did not succeed, a successful one that left no structured output
 * matching the schema (the action can skip itself and still report success), a
 * full review that spawned no reviewer, reviewers that never returned, or a PR
 * whose title and body could not be read. An empty outcome is a local run with
 * no step, not a failure.
 */
export function noVerdictReason(
  summary: ReviewSummary | null,
  stepOutcome: string,
  executionFile?: string,
): string | null {
  if (stepOutcome !== "" && stepOutcome !== "success") {
    return usageLimitReason(executionFile) ?? `Not reviewed: the review step's outcome was ${stepOutcome}; re-run`;
  }
  if (!summary) return "Not reviewed: the run left no structured output that matches the schema; re-run";
  // An incremental round may rightly find nothing to review in its delta (a
  // version bump, the author's fixes for the prior round). Red there could
  // never clear, because an errored record is never the next round's prior and
  // the same delta comes back.
  if (summary.review_mode === "full" && summary.reviewers_spawned.length === 0) {
    return "Not reviewed: no reviewer was spawned; re-run";
  }
  return incompleteReason(summary) ?? unreadPrReason(executionFile);
}

/** The least a reviewer of a diff that is not docs-only or tests-only may run on. */
const FLOORS = {
  security: { efforts: ["high"], says: "Opus high" },
  correctness: { efforts: ["high"], says: "Opus high" },
};

// `correctness` on a small change: SKILL.md §4's "~100 changed lines and fewer than 3 files", the 100 taken as exact.
const SMALL_CORRECTNESS = { efforts: ["medium", "high"], says: "Opus medium" };
const SMALL = { lines: 100, files: 2 };

/**
 * Where the orchestrator left the tier and adjudicator rules (SKILL.md §4 and §6).
 * The record lists them as process issues and the round keeps its verdict: the
 * review is billed and its findings hold. `diffType` is the preflight's, since
 * the floor cannot rest on the model's own reading of the diff. `sizeLine` is
 * the preflight's `Changed lines:` line; with none the orchestrator sized the
 * diff itself, so the change counts as small rather than risk a false floor
 * miss, and a correctness reviewer that passes only on that is listed as
 * unchecked.
 */
export function pipelineIssues(
  summary: ReviewSummary,
  diffType: string,
  adjudicatorCalls: number | null,
  sizeLine = "",
): ProcessIssue[] {
  const size = changedSize(sizeLine);
  const small = !size || (size.lines <= SMALL.lines && size.files <= SMALL.files);
  const found: string[] = [];
  if (summary.reviewers_spawned.length > 0) {
    const expected = diffType || "mixed";
    if (summary.diff_type && summary.diff_type !== expected) {
      found.push(`diff_type says ${summary.diff_type} where the preflight's Diff type line said ${expected}`);
    }
    const tiers = summary.reviewer_tiers ?? [];
    const listed = tiers.map((tier) => tier.area).filter((area) => area !== "validator").sort().join(",");
    const spawned = [...summary.reviewers_spawned].sort().join(",");
    if (tiers.length === 0) found.push("reviewer_tiers is missing");
    else if (listed !== spawned) found.push(`reviewer_tiers lists [${listed}] where reviewers_spawned lists [${spawned}]`);
    for (const { area, model, effort, reason } of expected === "mixed" ? tiers : []) {
      if (area !== "security" && area !== "correctness") continue;
      const floor = area === "correctness" && small ? SMALL_CORRECTNESS : FLOORS[area];
      if (model !== "opus" || !floor.efforts.includes(effort)) {
        found.push(`${area} ran on ${model} at ${effort}, below the ${floor.says} floor for a mixed diff: ${reason}`);
      }
    }
    const onSize = tiers.some((t) => t.area === "correctness" && t.model === "opus" && t.effort === "medium");
    if (expected === "mixed" && !size && onSize) {
      found.push("no readable `Changed lines:` line, so correctness at medium could not be checked against the small-change floor");
    }
  }
  const importants = summary.findings.filter((f) => f.tag === "important").length + summary.refuted_findings.length;
  if (adjudicatorCalls === 0 && importants > 0) {
    found.push(`no adjudicator call returned before consolidating ${importants} important finding(s)`);
  }
  return found.map((description) => ({ component: "orchestrator", description }));
}
