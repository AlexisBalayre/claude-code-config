import { z } from "zod";
import type { ReviewSummary } from "./review-metrics.schemas";

type PriorImportant = ReviewSummary["prior_importants"][number];
type OwnerResolution = "cut" | "overruled";

const conversationSchema = z.object({
  comments: z.array(z.object({ authorAssociation: z.string(), includesCreatedEdit: z.boolean(), body: z.string() })),
});

// REVIEW.md section 2's two marker lines. A cut names the issue it goes to.
const MARKER = /^review-(?:cut:[ \t]*`?([^\s`]+)`?[ \t]+#\d+|overrule:[ \t]*`?([^\s`]+))/gm;

/**
 * The `file:line` each standing marker names, from `gh pr view --json comments`:
 * only the repository owner's own comment counts, and only unedited. Throws on
 * any other shape, so an unread conversation never passes for an empty one.
 */
export function standingMarkers(conversation: string): Map<string, OwnerResolution> {
  const markers = new Map<string, OwnerResolution>();
  for (const comment of conversationSchema.parse(JSON.parse(conversation)).comments) {
    if (comment.authorAssociation !== "OWNER" || comment.includesCreatedEdit) continue;
    for (const [, cut, overruled] of comment.body.matchAll(MARKER)) {
      markers.set(cut ?? overruled, cut ? "cut" : "overruled");
    }
  }
  return markers;
}

function location(entry: { file: string | null; line: string | null }): string {
  return `${entry.file}:${entry.line}`;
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
  markers: Map<string, OwnerResolution>,
): PriorImportant[] {
  const held = new Map<string, PriorImportant>();
  const oldestFirst = [...records].sort((a, b) => String(a.timestamp).localeCompare(String(b.timestamp)));
  for (const record of oldestFirst) {
    for (const entry of (record.prior_importants ?? []) as PriorImportant[]) {
      const resolution = byOwner(entry) ? markers.get(location(entry)) : undefined;
      if (resolution) held.set(location(entry), { ...entry, status: "resolved", resolution });
    }
  }
  const rest = returned
    .filter((entry) => !held.has(location(entry)))
    .map((entry): PriorImportant =>
      byOwner(entry) && !markers.has(location(entry)) ? { ...entry, status: "unresolved", resolution: null } : entry,
    );
  return [...rest, ...held.values()];
}
