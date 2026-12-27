import type { MinorRange } from "./kept-verdict.utils";
import { REVIEW_DEPTHS, REVIEWER_AREAS, type ReviewDepth, type ReviewerArea } from "./review-metrics.schemas";

/**
 * Pure logic behind the review preflight. Head freshness,
 * tree cleanliness, and the full/incremental mode choice are arithmetic over
 * git facts, so they run as a deterministic CI step before the model starts
 * instead of as model turns that could stall on a permission prompt and exit
 * green over an unreviewed diff.
 */

/** A review-metrics record as the preflight reads it off `ci/review-metrics`. */
export interface PriorRecord {
  /** Branch-relative path, e.g. `records/123.json`; what the model `git show`s. */
  path: string;
  commit_sha: string | null;
  /** The base the round was reviewed against; null or absent when the record names none. */
  base_ref?: string | null;
  timestamp: string;
  is_error: boolean;
  /** A quick or area-restricted review, which left the rest of its head unreviewed. */
  partial: boolean;
  /** The nit ranges of a record that listed no important (`minorRanges`); null when it is no base for a kept verdict. */
  minors?: MinorRange[] | null;
}

/**
 * What a `@claude review` comment asks for: the words after the trigger on its
 * line, in any order, up to the first that is not a keyword, so prose after
 * the trigger (`@claude review, thanks!`) never reads as part of the request.
 * Words split on anything but letters and hyphens, so punctuation or markdown
 * around a keyword (`full.`, a code span, bold) never hides it, and a quote of
 * an earlier comment never stands in for this one's trigger. `areas` is empty
 * when the comment named none, leaving the orchestrator to gate them. `requirements`
 * is no keyword: it spawns only on a PR that names a ticket, so a review asked
 * for it alone could spawn nothing and fail.
 */
export function parseReviewRequest(comment: string): { full: boolean; depth: ReviewDepth; areas: ReviewerArea[] } {
  const unquoted = comment
    .split("\n")
    .filter((line) => !line.trimStart().startsWith(">"))
    .join("\n");
  const words =
    /@claude review\b(.*)/i
      .exec(unquoted)?.[1]
      .toLowerCase()
      .split(/[^a-z-]+/)
      .filter(Boolean) ?? [];
  let full = false;
  let depth: ReviewDepth = "standard";
  const areas = new Set<ReviewerArea>();
  for (const word of words) {
    const named = REVIEW_DEPTHS.find((candidate) => candidate === word);
    const area = REVIEWER_AREAS.find((candidate) => candidate === word && candidate !== "requirements");
    if (word === "full") full = true;
    else if (named) depth = named;
    else if (area) areas.add(area);
    else break;
  }
  return { full, depth, areas: [...areas] };
}

/**
 * Whether a review left part of its head unreviewed: a quick one, or one
 * restricted to named areas. Typed loosely because it also reads old records,
 * which carry neither field and were complete.
 */
export function isPartialReview(depth: unknown, areas: unknown): boolean {
  return depth === ("quick" satisfies ReviewDepth) || (Array.isArray(areas) && areas.length > 0);
}

/** The running workflow's repo-relative path, from `GITHUB_WORKFLOW_REF` (`<owner>/<repo>/<path>@<ref>`). */
export function workflowPath(workflowRef: string, repository: string): string | null {
  const path = workflowRef.split("@")[0];
  return repository && path.startsWith(`${repository}/`) ? path.slice(repository.length + 1) : null;
}

/** Working-tree paths from `git status --porcelain`, rename targets included. */
export function porcelainPaths(porcelain: string): string[] {
  const paths: string[] = [];
  for (const line of porcelain.split("\n")) {
    if (line.length < 4) continue;
    for (const path of line.slice(3).split(" -> ")) {
      paths.push(path.replace(/^"|"$/g, ""));
    }
  }
  return paths;
}

/** A positive integer from an env var, or the default when unset or malformed. */
export function positiveInt(raw: string | undefined, fallback: number): number {
  return /^[1-9]\d*$/.test(raw ?? "") ? Number(raw) : fallback;
}

/**
 * What a push gets once the PR may have used its paid rounds. A round is a
 * review of a head (REVIEW.md section 1); an errored record is no verdict and
 * did not complete, so it is not counted, while a quick or area-restricted one
 * was still paid for. Over budget, a head whose `claude-review` status is
 * already a verdict posted for this PR keeps it: the run that gave it may not
 * have persisted its record yet, so the records alone cannot tell that the head
 * was reviewed.
 */
export function budgetDecision(
  records: PriorRecord[],
  budget: number,
  headState: string | null,
): "review" | "hold" | "keep" {
  if (records.filter((record) => !record.is_error).length < budget) return "review";
  return headState === "success" || headState === "failure" ? "keep" : "hold";
}

/**
 * What a push gets. With `REVIEW_HOLD_READY_PUSHES` set it buys no round, and only
 * a `success` stands for a review: a `failure` says to re-run, not how to ask.
 */
export function pushDecision(
  records: PriorRecord[],
  budget: number,
  headState: string | null,
  hold: boolean,
): "review" | "hold" | "keep" | "held" {
  if (!hold) return budgetDecision(records, budget, headState);
  return headState === "success" ? "keep" : "held";
}

/**
 * The newest non-errored, complete record, or null when the PR has never had
 * one. A partial review is never the prior: an incremental round diffed from
 * its head would leave the areas it skipped unreviewed on everything before it.
 */
export function newestCleanRecord(records: PriorRecord[]): PriorRecord | null {
  let newest: PriorRecord | null = null;
  for (const record of records) {
    if (record.is_error || record.partial || record.commit_sha === null) continue;
    if (newest === null || record.timestamp > newest.timestamp) newest = record;
  }
  return newest;
}

/**
 * The base of the newest complete record of exactly `sha`: null when that record
 * names none, undefined when the head has no such record.
 */
export function recordedBase(records: PriorRecord[], sha: string): string | null | undefined {
  const record = newestCleanRecord(records.filter((candidate) => candidate.commit_sha === sha));
  return record === null ? undefined : (record.base_ref ?? null);
}

/**
 * The nit ranges of the newest complete record of exactly the head `before`, or
 * null when it has none, which is also what a head whose verdict was only kept
 * has (a kept head posts no record), so a kept verdict never chains.
 */
export function ownMinors(records: PriorRecord[], before: string): MinorRange[] | null {
  return newestCleanRecord(records.filter((record) => record.commit_sha === before))?.minors ?? null;
}

export type ModeDecision =
  | { kind: "skip-duplicate"; priorPath: string }
  | { kind: "full"; priorPath?: string }
  | { kind: "incremental"; fromSha: string; priorPath: string };

export function decideMode(args: {
  prior: PriorRecord | null;
  headSha: string;
  trigger: string;
  forceFull: boolean;
  /** A round of this PR that still counts was reviewed against another base. */
  baseChanged?: boolean;
  isAncestor: boolean;
  hasMerges: boolean;
  /** The prior head replayed onto the merge base (`replayOnTrunk`), or null. */
  trunkReplay: string | null;
}): ModeDecision {
  const { prior, headSha, trigger, forceFull, isAncestor, hasMerges, trunkReplay } = args;
  if (prior === null || prior.commit_sha === null) return { kind: "full" };
  // A full round names the prior record too, so open importants carry across it.
  const full: ModeDecision = { kind: "full", priorPath: prior.path };
  // An already-reviewed head re-reviews only on an explicit human request: a
  // synchronize or opened retrigger of the same SHA has nothing new to look at,
  // while a comment is a person asking again on purpose.
  // A delta from such a round would leave what the new base exposes unread.
  if (args.baseChanged) return full;
  if (prior.commit_sha === headSha) {
    return trigger === "comment" ? full : { kind: "skip-duplicate", priorPath: prior.path };
  }
  if (forceFull) return full;
  // A rebase or force-push breaks ancestry, so no delta is this PR's own
  // change. A merge folds other code into the delta: when it brought in only
  // the base, the prior head replayed onto the base leaves that code out; a
  // merge of anything else has no such stand-in.
  if (!isAncestor) return full;
  const fromSha = hasMerges ? trunkReplay : prior.commit_sha;
  return fromSha === null ? full : { kind: "incremental", fromSha, priorPath: prior.path };
}

// Never skipped, whatever a pattern says: the reviewers need these to judge the
// change, and a mis-set generated regex must not hide them.
const ALWAYS_REVIEWED =
  /^(\.github|\.claude|scripts)\/|(^|\/)(tests?|__tests__|__mocks__|__snapshots__|fixtures?)\/|\.(test|spec)\.[a-z]+$|_test\.[a-z]+$|(^|\/)test_[^\/]*$/;
const BUILT_IN_SKIPPED = /\.lock$|-lock\.(json|yaml)$|(^|\/)go\.sum$|\.min\.(js|css)$|\.map$/;

/**
 * `GENERATED_PATHS_REGEX` as `project.env` sets it, read as text because the
 * file is shell. Empty when unset or empty.
 */
export function generatedPathsRegex(projectEnv: string): string {
  return profileValue(projectEnv, "GENERATED_PATHS_REGEX");
}

/** One `project.env` value, read the same way. */
export function profileValue(projectEnv: string, key: string): string {
  const match = new RegExp(`^${key}=(?:'([^']*)'|"((?:[^"\\\\]|\\\\.)*)"|(\\S*))\\s*$`, "m").exec(projectEnv);
  if (!match) return "";
  return match[1] ?? match[2]?.replace(/\\(["\\$`])/g, "$1") ?? match[3] ?? "";
}

/**
 * Splits `git diff --numstat -z` into the lines a person wrote and
 * the paths nobody did: lockfiles, minified bundles, source maps and the
 * project's generated files. An unusable regex drops only its own pattern; a
 * path with a control character is reviewed, never named, so it cannot forge a
 * line of the invocation.
 */
export function reviewableChanges(
  numstatZ: string,
  generatedRegex: string,
  builtIn = BUILT_IN_SKIPPED,
): { lines: number; files: number; skipped: string[] } {
  let generated: RegExp | null = null;
  try {
    generated = generatedRegex ? new RegExp(generatedRegex) : null;
  } catch {
    // fail toward reviewing: the built-in patterns still apply
  }
  let lines = 0;
  let files = 0;
  const skipped: string[] = [];
  const tokens = numstatZ.split("\0");
  for (let i = 0; i < tokens.length; i += 1) {
    const match = /^(\S+)\t(\S+)\t([\s\S]*)$/.exec(tokens[i]);
    if (!match) continue;
    // A rename leaves the path empty and puts the old and new paths in the next two tokens.
    let path = match[3];
    if (path === "") {
      path = tokens[i + 2] ?? "";
      i += 2;
    }
    const named = !/[\u0000-\u001f\u007f-\u009f\u2028\u2029]/.test(path);
    if (named && !ALWAYS_REVIEWED.test(path) && (builtIn.test(path) || generated?.test(path))) {
      skipped.push(path);
      continue;
    }
    files += 1;
    lines += (Number(match[1]) || 0) + (Number(match[2]) || 0);
  }
  return { lines, files, skipped };
}

// Read by an agent as instructions, whatever the extension says: never docs or tests alone.
const INSTRUCTIONS =
  /(^|\/)(\.claude|\.github)\/|(^|\/)(\.agents|\.codex|\.cursor|\.windsurf|\.gemini|skills|agents|commands|docs\/(conventions|adr))\/.*\.mdx?$|(^|\/)(claude(\.local)?|agents[^/]*|gemini|skill|review|review-manifest)\.md$/i;
const PROSE = /\.(md|mdx|rst|adoc)$/i;
// A test by its name, or test data by its directory; a helper or a config beside them is neither.
// The name counts on source files alone: an API spec or a test compose file is not a test.
const TEST =
  /((\.(test|spec)|_test)\.([cm]?[jt]sx?|py|go|rs|rb|java|kt|swift|cs|php|exs?|c|cc|cpp)|\.snap)$|(^|\/)test_[^/]*\.py$|(^|\/)tests\/.*\.rs$|(^|\/)(testdata|(tests?|__tests__)\/(.*\/)?fixtures?)\/(.*\/)?(?!(package|tsconfig[^/]*)\.json$)[^/]*\.(json|jsonl|ya?ml|csv|txt|xml|html)$/;

export type DiffType = "docs-only" | "tests-only" | "mixed";

/**
 * What a `git diff --numstat -z` changes: prose alone, tests alone, or anything
 * else. Both ends of a rename count, and no path at all is `mixed`, the type
 * that lifts nothing from the reviewers' floor.
 */
export function diffType(numstatZ: string): DiffType {
  const paths = numstatZ
    .split("\0")
    .map((token) => token.replace(/^(\d+|-)\t(\d+|-)\t/, ""))
    .filter(Boolean);
  const every = (kind: RegExp) => paths.length > 0 && paths.every((path) => kind.test(path) && !INSTRUCTIONS.test(path));
  if (every(PROSE)) return "docs-only";
  return every(TEST) ? "tests-only" : "mixed";
}

/** The invocation's `Changed lines:` line, which the metrics step reads back with `changedSize`. */
export function changedLine(lines: number, files: number): string {
  return `Changed lines: ${lines} across ${files} reviewable files`;
}

/** The counts of a `changedLine`, or null when the preflight could not size the change. */
export function changedSize(line: string): { lines: number; files: number } | null {
  const match = /^Changed lines: (\d+) across (\d+) reviewable files$/.exec(line);
  return match ? { lines: Number(match[1]), files: Number(match[2]) } : null;
}

// The line goes into every reviewer's brief, so a regenerated tree of thousands
// of files would cost its paths once per reviewer.
const SKIPPED_NAMED = 20;

/** The invocation's `Skipped files:` line: the first paths by name, then a count. */
export function skippedLine(skipped: string[]): string {
  const rest = skipped.length - SKIPPED_NAMED;
  return `Skipped files: ${skipped.slice(0, SKIPPED_NAMED).join(", ")}${rest > 0 ? `, and ${rest} more` : ""}`;
}
