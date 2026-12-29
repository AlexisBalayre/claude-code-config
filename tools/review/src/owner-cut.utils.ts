import { z } from "zod";
import type { ReviewSummary } from "./review-metrics.schemas";

type PriorImportant = ReviewSummary["prior_importants"][number];
type OwnerResolution = "cut" | "overruled";

const conversationSchema = z.object({
  comments: z.array(z.object({ authorAssociation: z.string(), includesCreatedEdit: z.boolean(), body: z.string() })),
});

// REVIEW.md section 2's two marker lines, whose location is `file:ranges` with
// ranges a list such as `12, 40-42`. A cut also names the issue it goes to.
const MARKER =
  /^review-(cut|overrule):[ \t]*`?([^\s`]+):(\d+(?:[ \t]*-[ \t]*\d+)?(?:[ \t]*,[ \t]*\d+(?:[ \t]*-[ \t]*\d+)?)*)`?[.,]?([ \t]+#\d+)?/gm;

export interface OwnerMarker {
  file: string;
  from: number;
  to: number;
  resolution: OwnerResolution;
}

export function lineRanges(text: string | null): { from: number; to: number }[] {
  return (text ?? "").split(",").flatMap((part) => {
    const match = /^\s*(\d+)(?:\s*-\s*(\d+))?/.exec(part);
    return match ? [{ from: Number(match[1]), to: Number(match[2] ?? match[1]) }] : [];
  });
}

/**
 * The lines each standing marker names, from `gh pr view --json comments`: only
 * the repository owner's own comment counts, and only unedited. Throws on any
 * other shape, so an unread conversation never passes for an empty one.
 */
export function standingMarkers(conversation: string): OwnerMarker[] {
  const markers: OwnerMarker[] = [];
  for (const comment of conversationSchema.parse(JSON.parse(conversation)).comments) {
    if (comment.authorAssociation !== "OWNER" || comment.includesCreatedEdit) continue;
    for (const [, verb, file, lines, issue] of comment.body.matchAll(MARKER)) {
      if (verb === "cut" && !issue) continue;
      const resolution = verb === "cut" ? "cut" : "overruled";
      markers.push(...lineRanges(lines).map((range) => ({ file, ...range, resolution }) satisfies OwnerMarker));
    }
  }
  return markers;
}

// Overlap, not equality: an inline comment shows the first or the last line of
// its finding's range, so that is the line the owner has to hand.
function namedBy(entry: PriorImportant, markers: OwnerMarker[]): OwnerResolution | undefined {
  const ranges = lineRanges(entry.line);
  return markers.findLast(
    (marker) => marker.file === entry.file && ranges.some((lines) => marker.from <= lines.to && lines.from <= marker.to),
  )?.resolution;
}

// A marker is `file:line`, so none can be written for an entry that lacks either.
function nameable(entry: PriorImportant): boolean {
  return entry.file !== null && lineRanges(entry.line).length > 0;
}

// Which finding an entry is a copy of. Its line moves with the head between
// rounds; its description is copied from the prior record.
function finding(entry: PriorImportant): string {
  return `${entry.file}\n${entry.description ?? entry.line}`;
}

function byOwner(entry: PriorImportant): boolean {
  return entry.resolution === "cut" || entry.resolution === "overruled";
}

/**
 * The round's `prior_importants` with the owner's cuts and overrules carried by
 * code: an entry any earlier record closed that way stays closed while a marker
 * names it, whatever the model returned, and one no marker names any more is
 * not closed on the model's word.
 */
export function carryOwnerCuts(
  returned: PriorImportant[],
  records: Record<string, unknown>[],
  markers: OwnerMarker[],
): PriorImportant[] {
  const held = new Map<string, PriorImportant>();
  for (const record of records) {
    for (const entry of (record.prior_importants ?? []) as PriorImportant[]) {
      const resolution = byOwner(entry) ? namedBy(entry, markers) : undefined;
      if (resolution) held.set(finding(entry), { ...entry, status: "resolved", resolution });
    }
  }
  const rest = returned
    .filter((entry) => !held.has(finding(entry)))
    .map((entry): PriorImportant =>
      byOwner(entry) && nameable(entry) && !namedBy(entry, markers)
        ? { ...entry, status: "unresolved", resolution: null }
        : entry,
    );
  return [...rest, ...held.values()];
}
