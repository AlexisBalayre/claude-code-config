import { ownMinors, type PriorRecord } from "./preflight.utils";
import { successVerdict } from "./rebase-only.utils";

/** The most lines one nit may span for its round to be a base for a kept verdict. */
const MAX_MINOR_LINES = 20;

/** A line range of one file, 1-based and inclusive. */
export interface MinorRange {
  file: string;
  from: number;
  to: number;
}

/**
 * The status description a kept verdict carries: the reviewed head it came
 * from, which `ready-check` and `board` match against the newest round, then
 * that round's count text after the last `; `, which they read the importants
 * from. A verdict that was kept already names the same reviewed head again.
 */
export function keptDescription(before: string, verdict: string): string {
  const kept = /^Verdict kept from ([0-9a-f]{7}); /.exec(verdict);
  const cut = verdict.lastIndexOf("; ");
  const count = cut < 0 ? verdict : verdict.slice(cut + 2);
  return `Verdict kept from ${kept?.[1] ?? before.slice(0, 7)}; ${count}`;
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

/** A head's `claude-review` status. */
export interface HeadReview {
  state: string;
  description: string;
}

/**
 * Reads the `<state>\t<description>` line the status query prints. The caller's
 * trim drops the tab of an empty description, so a line with no tab is a state
 * alone; an empty line is no status.
 */
export function parseHeadReview(line: string): HeadReview | null {
  if (line === "") return null;
  const tab = line.indexOf("\t");
  return tab < 0 ? { state: line, description: "" } : { state: line.slice(0, tab), description: line.slice(tab + 1) };
}

/**
 * True when the head's `claude-review` status is already a verdict of its own
 * (anything but unset or `pending`, which is only a wait): a carry never
 * overwrites it. A success that already reads `carried`, the description this
 * carry would post, is no verdict of its own, so a re-run re-carries for free.
 */
export function hasOwnVerdict(review: HeadReview | null, carried: string): boolean {
  if (review === null || review.state === "pending") return false;
  return !(review.state === "success" && review.description === carried);
}

/** The most open PRs the shared-head check lists. */
export const OPEN_PR_LIMIT = 1000;

/**
 * True when an open PR other than `pr` has one of `shas` as its head, or the
 * list is full and so may be cut.
 */
export function headsAnotherPr(open: { number: number; headRefOid: string }[], pr: number, shas: string[]): boolean {
  return open.length >= OPEN_PR_LIMIT || open.some((other) => other.number !== pr && shas.includes(other.headRefOid));
}

/**
 * Copies `before`'s `success` verdict to `head` and returns true, or returns
 * false having posted nothing: the event must be this push (`before` a full sha
 * other than `head`, `after` the head), `head` must have no verdict of its own,
 * `before` must hold a `success` verdict, `samePush` must clear the push, and
 * neither sha may head another PR (`sharedHead`): a status belongs to the
 * commit, so it would be that PR's verdict, or show on that PR.
 * Any failure along the way answers false, so the PR reviews as usual.
 */
export function keepVerdict(args: {
  head: string;
  before: string;
  after: string | undefined;
  repository: string;
  runId: string;
  gh: (...args: string[]) => string;
  headReview: (sha: string) => HeadReview | null;
  fetchBefore: (before: string) => boolean;
  samePush: (before: string) => boolean;
  sharedHead: (shas: string[]) => boolean;
}): boolean {
  const { head, before, after, repository, runId, gh, headReview, fetchBefore, samePush, sharedHead } = args;
  if (!/^[0-9a-f]{40}$/.test(before) || before === head || after !== head) return false;
  try {
    const verdict = successVerdict(JSON.parse(gh("api", `repos/${repository}/commits/${before}/status`)));
    if (verdict === null) return false;
    const carried = keptDescription(before, verdict);
    // A re-sent run replays its old event: never post over a head that already has a verdict of its own.
    if (hasOwnVerdict(headReview(head), carried)) return false;
    if (!fetchBefore(before)) return false;
    if (!samePush(before)) return false;
    if (sharedHead([before, head])) return false;
    gh(
      "api",
      "--method",
      "POST",
      `repos/${repository}/statuses/${head}`,
      "-f",
      "state=success",
      "-f",
      "context=claude-review",
      "-f",
      `description=${carried}`,
      "-f",
      `target_url=https://github.com/${repository}/actions/runs/${runId}`,
    );
    return true;
  } catch {
    return false;
  }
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
