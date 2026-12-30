import { lineRanges } from "./owner-cut.utils";
import {
  type Finding,
  REVIEWER_AREAS,
  type RefutedFinding,
  type ReviewSummary,
  type SuppressedFinding,
} from "./review-metrics.schemas";

/**
 * Renders what the poster submits: the review body, and the line comment for
 * each important anchored inline on the diff. Everything else the run
 * confirmed, and everything validation refuted, renders in the body in
 * collapsed sections, so severity decides how loudly a finding is displayed,
 * never whether it is displayed at all.
 */

type Listed = Pick<Finding, "file" | "line" | "area" | "description"> & { body?: string | null };

const TAG_RANK: Record<Finding["tag"], number> = { important: 0, nit: 1, "pre-existing": 2 };

function sortedRanges(line: string | null) {
  return lineRanges(line).sort((a, b) => a.from - b.from || a.to - b.to);
}

/**
 * Parallel reviewers can name one problem twice: findings of one file, line
 * ranges and rule are one, and the one with the strongest tag survives whole. A
 * finding missing any of the three is never merged.
 */
export function mergeDuplicateFindings(findings: Finding[]): Finding[] {
  const merged = new Map<string, Finding>();
  for (const [index, finding] of findings.entries()) {
    const { file, rule } = finding;
    const ranges = sortedRanges(finding.line);
    const key = file && rule && ranges.length > 0 ? JSON.stringify([file, rule, ranges]) : String(index);
    const kept = merged.get(key);
    if (!kept || TAG_RANK[finding.tag] < TAG_RANK[kept.tag]) merged.set(key, finding);
  }
  return [...merged.values()];
}

function byPlace(a: Finding, b: Finding): number {
  const firstLine = (finding: Finding) => sortedRanges(finding.line)[0]?.from ?? 0;
  return (a.file ?? "").localeCompare(b.file ?? "") || firstLine(a) - firstLine(b);
}

export function findingLine(finding: Listed): string {
  const location = finding.file
    ? `\`${finding.file}${finding.line ? `:${finding.line}` : ""}\``
    : "location unrecorded";
  return `- ${location} (${finding.area}): ${finding.body ?? finding.description}`;
}

function isPlainLanguage(info: string): boolean {
  const language = info.trim();
  return /^[\w+#.-]*$/.test(language) && !/^suggestion/i.test(language);
}

// GitHub turns a block whose language is `suggestion` into a "Commit suggestion"
// button in a line comment, and a finding's text can quote what a PR or issue
// author wrote. GitHub decodes the info string first (`&#115;uggestion` counts)
// and opens a fence after any container prefix, so a fence opener whose language
// is not a plain token, or starts with `suggestion`, gets `text` as its language.
// A raw `<pre lang="suggestion">` renders the same block. Only a full parser
// knows where that tag ends inside markdown, but its name follows `<` directly,
// so a zero-width space there stops it opening and the text reads as it did.
function inertFences(markdown: string): string {
  return markdown
    .replace(
      // A label ends at its first unescaped `]`, so a line of labels splits only
      // one way; a lazy `.*?` would backtrack exponentially on `[^a]:[^a]:...`.
      /^((?:[^\S\r\n]*(?:>|[-+*]|\d{1,9}[.)]|\[\^(?:\\.|[^\]\\\r\n])*\]:))*[^\S\r\n]*)(`{3,}|~{3,})(.*)$/gm,
      (match, prefix: string, fence: string, info: string) =>
        // A backtick in a backtick fence's info string makes it inline code.
        isPlainLanguage(info) || (fence.startsWith("`") && info.includes("`"))
          ? match
          : `${prefix}${fence}text ${info}`,
    )
    .replace(/<(?=pre\b)/gi, "<\u200b");
}

export function commentBody(finding: Finding, relocatedFrom: number | null, committable = relocatedFrom === null): string {
  const parts: string[] = [];
  if (relocatedFrom !== null) parts.push(inertFences(`Re: \`${finding.file}:${relocatedFrom}\``), "");
  // A comment that opens with a hidden line is read as the poster's own marker.
  parts.push(inertFences(finding.body ?? finding.description).replace(/^(\s*)<!--/, "$1<!\u200b--"));
  if (finding.suggestion !== null) {
    // Longer than any backtick run in the suggestion, so its code can never
    // close the fence early; a committable one is posted exactly as written.
    const runs = finding.suggestion.match(/`+/g) ?? [];
    const fence = "`".repeat(Math.max(3, ...runs.map((run) => run.length + 1)));
    // A committable suggestion rewrites the lines its comment covers, so on a
    // relocated anchor, or one that covers only part of the finding's lines, it
    // would replace the wrong code: an inert fence, and inert text inside it,
    // because a fence the body leaves open makes this fence its close and the
    // suggestion text live markdown.
    parts.push(
      "",
      ...(committable
        ? [`${fence}suggestion`, finding.suggestion]
        : [fence, inertFences(finding.suggestion)]),
      fence,
    );
  }
  return parts.join("\n");
}

function refutedLine(finding: RefutedFinding): string {
  return `${findingLine(finding)}\n  - refuted: ${finding.refutation}`;
}

function detailsBlock(label: string, lines: string[]): string[] {
  return ["", "<details>", `<summary>${label}</summary>`, "", ...lines, "", "</details>"];
}

function plural(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? "" : "s"}`;
}

export const DEFAULT_MAX_MINORS = 5;

export function collapsedSections(summary: ReviewSummary, maxMinors = DEFAULT_MAX_MINORS): string[] {
  // Nits take the cap first: they are about this change, pre-existing ones are not.
  const placed = summary.findings.toSorted(byPlace);
  const allNits = placed.filter((finding) => finding.tag === "nit");
  const allPreExisting = placed.filter((finding) => finding.tag === "pre-existing");
  const nits = allNits.slice(0, maxMinors);
  const preExisting = allPreExisting.slice(0, maxMinors - nits.length);
  const omitted = allNits.length + allPreExisting.length - nits.length - preExisting.length;
  const sections: string[] = [];
  if (nits.length > 0) {
    // description, not body: sub-important findings carry no body by contract.
    sections.push(...detailsBlock(`${plural(nits.length, "minor issue")} (not blocking)`, nits.map(findingLine)));
  }
  if (preExisting.length > 0) {
    sections.push(
      ...detailsBlock(
        `${plural(preExisting.length, "pre-existing issue")} (predate this diff)`,
        preExisting.map(findingLine),
      ),
    );
  }
  if (omitted > 0) sections.push("", `${plural(omitted, "more minor issue")} not shown.`);
  if (summary.refuted_findings.length > 0) {
    // Displayed so a validator that over-killed a real finding is catchable by
    // the one reader who can tell: nothing else surfaces that failure mode.
    sections.push(
      ...detailsBlock(
        `${plural(summary.refuted_findings.length, "finding")} refuted by validation`,
        summary.refuted_findings.map(refutedLine),
      ),
    );
  }
  return sections;
}

function issueLines(summary: ReviewSummary | null): string[] {
  return (summary?.process_issues ?? []).map((issue) => `- **${issue.component}**: ${issue.description}`);
}

/** Earlier importants a round still lists `unresolved`: each counts toward the status and the body until a round marks it resolved. */
export function openPriors(summary: ReviewSummary | null): ReviewSummary["prior_importants"] {
  return (summary?.prior_importants ?? []).filter((prior) => prior.status === "unresolved");
}

/** The `claude-review` status description; `ready-check` parses the `N important finding(s)` form. */
export function outcomeDescription(importants: number): string {
  return importants > 0 ? `${importants} important finding(s)` : "no blocking issues";
}

function placedLine({ file, line, description }: SuppressedFinding): string {
  const location = file ? `\`${file}${line ? `:${line}` : ""}\`` : "location unrecorded";
  return `- ${location}${description ? `: ${description}` : ""}`;
}

function openPriorLines(open: ReviewSummary["prior_importants"]): string[] {
  if (open.length === 0) return [];
  return [`${plural(open.length, "earlier important finding")} still open:`, "", ...open.map(placedLine)];
}

/** Shown so a 👎 that silenced a real finding is catchable. */
export function suppressedSection(suppressed: SuppressedFinding[]): string[] {
  if (suppressed.length === 0) return [];
  const label = `${plural(suppressed.length, "finding")} ruled a false positive by 👎`;
  return detailsBlock(label, suppressed.map(placedLine));
}

/** `noVerdict` is `noVerdictReason`'s answer for the round: the one rule for whether this body may read as a review. */
export function bodyLines(
  summary: ReviewSummary | null,
  noVerdict: string | null,
  unanchored: Finding[],
  anchoredCount: number,
  maxMinors = DEFAULT_MAX_MINORS,
): string[] {
  if (noVerdict !== null || summary === null) {
    const blockers = issueLines(summary);
    return [
      `**${noVerdict ?? "Not reviewed"}.** Nothing in this round is a verdict on the diff.`,
      ...(blockers.length ? ["", "What stopped it:", "", ...blockers] : []),
      "",
      "Comment `@claude review` to run it again.",
    ];
  }

  if (summary.reviewers_spawned.length === 0) {
    const notes = issueLines(summary);
    const since = summary.incremental_from_sha?.slice(0, 7) ?? "the prior review";
    const open = openPriorLines(openPriors(summary));
    return [
      `No reviewer was spawned for the changes since ${since}.`,
      ...(open.length ? ["", ...open] : []),
      ...(notes.length ? ["", ...notes] : []),
    ];
  }

  const spawned = [...new Set(summary.reviewers_spawned)];
  // requirements runs only when the PR names a ticket, so its absence is no gap to report.
  const skipped = REVIEWER_AREAS.filter((area) => !spawned.includes(area) && area !== "requirements");
  const coverage = `Checked ${spawned.join(", ")}.${skipped.length ? ` Skipped ${skipped.join(", ")}.` : ""}`;
  const scope =
    summary.review_mode === "incremental" && summary.incremental_from_sha
      ? `Incremental review of the changes since ${summary.incremental_from_sha.slice(0, 7)}. `
      : "";

  const sections = collapsedSections(summary, maxMinors);
  const open = openPriors(summary);
  if (anchoredCount === 0 && unanchored.length === 0 && open.length === 0 && sections.length === 0) {
    return [`No issues found. ${scope}${coverage}`];
  }

  const lines: string[] = [];
  if (anchoredCount > 0) {
    lines.push(`${plural(anchoredCount, "important finding")} on the diff.`);
  }
  if (unanchored.length > 0) {
    if (lines.length > 0) lines.push("");
    lines.push(
      `${plural(unanchored.length, "important finding")} with no line in this diff to anchor to:`,
      "",
      ...unanchored.map(findingLine),
    );
  }
  if (open.length > 0) {
    if (lines.length > 0) lines.push("");
    lines.push(...openPriorLines(open));
  }
  if (lines.length === 0) lines.push("No blocking issues found.");
  return [...lines, ...sections, "", `${scope}${coverage}`];
}
