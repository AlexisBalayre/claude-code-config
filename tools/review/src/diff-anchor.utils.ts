/**
 * Maps a finding's location onto a line GitHub will accept an inline comment.
 * The poster owns this rather than the model: the answer is
 * arithmetic over the diff, and an off-by-one here would be silent and
 * systematic on every review.
 */

/**
 * Right-side line numbers a comment may anchor to, read from `--unified=0` hunk
 * headers. Deliberately a subset of what GitHub accepts, whose diff view also
 * carries three context lines either side: every line here is certainly in the
 * PR's diff, which is what keeps a comment's post from 422ing on a bad position.
 * A pure-deletion hunk (`+n,0`) contributes nothing, having no right side.
 */
export function commentableLines(diff: string): number[] {
  const lines: number[] = [];
  for (const line of diff.split("\n")) {
    const header = /^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@/.exec(line);
    if (!header) continue;
    const start = Number(header[1]);
    const count = header[2] === undefined ? 1 : Number(header[2]);
    for (let offset = 0; offset < count; offset++) lines.push(start + offset);
  }
  return lines;
}

/** The text of right-side line `line` in a `--unified=0` diff, "" when the diff does not add it. */
export function addedLine(diff: string, line: number): string {
  let at = 0;
  for (const row of diff.split("\n")) {
    const header = /^@@ -\d+(?:,\d+)? \+(\d+)/.exec(row);
    if (header) at = Number(header[1]);
    // Past the first hunk header, so the `+++` of the file header is not a line.
    else if (at > 0 && row.startsWith("+")) {
      if (at === line) return row.slice(1);
      at += 1;
    }
  }
  return "";
}

/**
 * The line the comment actually attaches to. GitHub rejects a position outside
 * the diff, so a finding whose true line was never changed is pulled to the
 * nearest line that was. Uncapped by design: a distant anchor
 * carrying its true location still reaches the author on the code, where a
 * bullet demoted into the summary is read less.
 */
export function resolveAnchor(commentable: number[], target: number): number | null {
  let best: number | null = null;
  let bestDistance = Number.POSITIVE_INFINITY;
  for (const line of commentable) {
    const distance = Math.abs(line - target);
    if (distance < bestDistance) {
      best = line;
      bestDistance = distance;
    }
  }
  return best;
}

/** The widest range a suggestion may replace in one commit. */
const MAX_SPAN_LINES = 20;

/**
 * The lines a comment can span with a committable suggestion, when `line` is exactly `N` or
 * `N-M`, no wider than the cap, and the diff adds every one of them. GitHub also accepts a span
 * whose unchanged middle lines are hunk context, which a suggestion would then rewrite.
 */
export function committableSpan(line: string | null, commentable: number[]): { from: number; to: number } | null {
  const match = /^\s*(\d+)(?:\s*-\s*(\d+))?\s*$/.exec(line ?? "");
  if (!match) return null;
  const from = Number(match[1]);
  const to = Number(match[2] ?? from);
  if (to < from || to - from >= MAX_SPAN_LINES) return null;
  for (let at = from; at <= to; at++) if (!commentable.includes(at)) return null;
  return { from, to };
}

/** The line a finding points at; a range such as `105-107` anchors at its start. */
export function trueLine(line: string | null): number | null {
  const match = /^\s*(\d+)/.exec(line ?? "");
  return match ? Number(match[1]) : null;
}
