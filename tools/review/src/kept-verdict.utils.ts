import { ownMinors, type PriorRecord } from "./preflight.utils";

/** The most lines one nit may span for its round to be a base for a kept verdict. */
const MAX_MINOR_LINES = 20;

/** A line range of one file, 1-based and inclusive. */
export interface MinorRange {
  file: string;
  from: number;
  to: number;
}

/**
 * The status description a kept verdict carries: where it came from, then the
 * old head's own count text after the last `; `, which `ready-check` and `board`
 * read the importants from. A description that is already kept loses its prefix
 * first, so the count stays the only text after the last `; `.
 */
export function keptDescription(before: string, verdict: string): string {
  const cut = verdict.lastIndexOf("; ");
  const count = cut < 0 ? verdict : verdict.slice(cut + 2);
  return `Verdict kept from ${before.slice(0, 7)}; ${count}`;
}

/**
 * The nit line ranges of a round's record, or null when the record is no base
 * for a kept verdict: it lists an important or an unresolved earlier one, or a
 * nit has no file or a line this cannot read as `N` or `N-M`.
 */
export function minorRanges(record: unknown): MinorRange[] | null {
  if (typeof record !== "object" || record === null) return null;
  const { findings, prior_importants: earlier } = record as { findings?: unknown; prior_importants?: unknown };
  if (!Array.isArray(findings) || !Array.isArray(earlier)) return null;
  if (earlier.some((entry) => entry?.status !== "resolved")) return null;
  const ranges: MinorRange[] = [];
  for (const finding of findings) {
    if (finding?.tag === "important") return null;
    if (finding?.tag !== "nit") continue;
    const match = /^(\d+)(?:-(\d+))?$/.exec(typeof finding.line === "string" ? finding.line.trim() : "");
    if (typeof finding.file !== "string" || finding.file === "" || match === null) return null;
    const from = Number(match[1]);
    const to = match[2] === undefined ? from : Number(match[2]);
    // A nit names a few lines: a wide range is a model's way of covering a whole file.
    if (from < 1 || to < from || to - from >= MAX_MINOR_LINES) return null;
    ranges.push({ file: finding.file, from, to });
  }
  return ranges;
}

/**
 * True only when every hunk of a `git diff -U0` rewrites lines inside the given
 * ranges of the old side, in the same path, and adds no more lines than it
 * removes: a pure insertion or a growing hunk answers false. A rename, a new or deleted file, a mode change or a binary
 * file answers false, and so does any line this cannot read: a free pass is
 * never the fallback.
 */
export function onlyMinorLines(diff: string, minors: MinorRange[]): boolean {
  let file: string | null = null;
  for (const line of diff.split("\n")) {
    if (line.startsWith("diff --git ")) {
      const paths = /^diff --git a\/(.+) b\/(.+)$/.exec(line);
      if (paths === null || paths[1] !== paths[2]) return false;
      file = paths[1];
    } else if (/^(rename |copy |new file|deleted file|old mode|new mode|similarity |Binary files|GIT binary patch)/.test(line)) {
      return false;
    } else if (line.startsWith("@@")) {
      const hunk = /^@@ -(\d+)(?:,(\d+))? \+\d+(?:,(\d+))? @@/.exec(line);
      if (hunk === null || file === null) return false;
      const start = Number(hunk[1]);
      const count = hunk[2] === undefined ? 1 : Number(hunk[2]);
      const added = hunk[3] === undefined ? 1 : Number(hunk[3]);
      // A fix swaps lines for as many or fewer: a hunk that grows, or only inserts, adds code
      // no round read.
      if (count === 0 || added > count) return false;
      if (!minors.some((minor) => minor.file === file && minor.from <= start && start + count - 1 <= minor.to)) {
        return false;
      }
    }
  }
  return true;
}

/**
 * True when the head's `claude-review` state is already a verdict (anything but
 * unset or `pending`, which is only a wait): a carry never overwrites it.
 */
export function hasOwnVerdict(state: string | null): boolean {
  return state !== null && state !== "pending";
}

/**
 * True when the push `before..head` only rewrites the lines of the nits of
 * `before`'s own round: `before` has a clean record with no important, `head`
 * has no record of its own, `before` is an ancestor with no merge in the range,
 * and the zero-context diff stays inside the nit ranges. Any doubt answers false.
 */
export function minorOnlyPush(args: {
  before: string;
  head: string;
  records: PriorRecord[];
  git: (...args: string[]) => string;
  gitOk: (...args: string[]) => boolean;
}): boolean {
  const { before, head, records, git, gitOk } = args;
  if (records.some((record) => record.commit_sha === head)) return false;
  const minors = ownMinors(records, before);
  if (minors === null) return false;
  if (!gitOk("merge-base", "--is-ancestor", before, head) || git("rev-list", `${before}..${head}`, "--merges") !== "") {
    return false;
  }
  // --no-renames: a rename shows as a delete and an add, which no nit range covers.
  return onlyMinorLines(git("diff", "-U0", "--no-color", "--no-ext-diff", "--no-renames", before, head), minors);
}
