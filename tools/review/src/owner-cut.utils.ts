import { z } from "zod";
import type { ReviewSummary } from "./review-metrics.schemas";

type PriorImportant = ReviewSummary["prior_importants"][number];
type OwnerResolution = "cut" | "overruled";

const conversationSchema = z.object({
  comments: z.array(z.object({ authorAssociation: z.string(), includesCreatedEdit: z.boolean(), body: z.string() })),
});

// REVIEW.md section 2's two marker lines. A cut names the issue it goes to.
const MARKER = /^review-(?:cut:[ \t]*`?([^\s`]+)`?[ \t]+#\d+|overrule:[ \t]*`?([^\s`]+))/gm;

export interface OwnerMarker {
  file: string;
  from: number;
  to: number;
  resolution: OwnerResolution;
}

// `N` or `N-M`; whatever follows (a comma, a full stop) is not part of the lines.
function lineRange(text: string | null): { from: number; to: number } | null {
  const match = /^\s*(\d+)(?:\s*-\s*(\d+))?/.exec(text ?? "");
  return match ? { from: Number(match[1]), to: Number(match[2] ?? match[1]) } : null;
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
    for (const [, cut, overruled] of comment.body.matchAll(MARKER)) {
      const token = cut ?? overruled;
      const colon = token.lastIndexOf(":");
      const lines = lineRange(token.slice(colon + 1));
      if (colon > 0 && lines) markers.push({ file: token.slice(0, colon), ...lines, resolution: cut ? "cut" : "overruled" });
    }
  }
  return markers;
}

// Overlap, not equality: an inline comment sits on the first line of its
// finding's range, so that is the line the owner has to hand.
function namedBy(entry: PriorImportant, markers: OwnerMarker[]): OwnerResolution | undefined {
  const lines = lineRange(entry.line);
  if (!lines) return undefined;
  return markers.findLast(
    (marker) => marker.file === entry.file && marker.from <= lines.to && lines.from <= marker.to,
  )?.resolution;
}

function location(entry: PriorImportant): string {
  return `${entry.file}:${entry.line}`;
}

function finding(entry: PriorImportant): string {
  return `${location(entry)}\n${entry.description}`;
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
  const heldAt = new Set<string>();
  for (const record of records) {
    for (const entry of (record.prior_importants ?? []) as PriorImportant[]) {
      const resolution = byOwner(entry) ? namedBy(entry, markers) : undefined;
      if (!resolution) continue;
      held.set(finding(entry), { ...entry, status: "resolved", resolution });
      heldAt.add(location(entry));
    }
  }
  // A finding raised since on a cut's line has its own description and no owner
  // resolution: it is not the model's copy of the cut, so it stays.
  const rest = returned
    .filter((entry) => !(heldAt.has(location(entry)) && (byOwner(entry) || held.has(finding(entry)))))
    .map((entry): PriorImportant =>
      byOwner(entry) && !namedBy(entry, markers) ? { ...entry, status: "unresolved", resolution: null } : entry,
    );
  return [...rest, ...held.values()];
}
