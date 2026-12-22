/**
 * The review's one summary comment per pull request, edited each round. Its
 * second line records the round, which `ready-check` and `board` read, since a
 * round that leaves its verdict here posts no review they could count.
 */

export const SUMMARY_MARKER = "<!-- claude-review-summary -->";

const RECORD = /^<!-- review-round:(\{[^<>\n]*\}) -->$/;
const FULL_OPEN = "<!-- full-pass -->";
const FULL_CLOSE = "<!-- /full-pass -->";

/** A `gh --jq` filter that prints the bot's summary comments, one JSON object a line. */
export const SUMMARY_FILTER = `.[] | select(.user.login == "github-actions[bot]" and (.body | startswith("${SUMMARY_MARKER}"))) | {id, body}`;

export interface SummaryComment {
  id: number;
  body: string;
}

/** The newest of the comments `SUMMARY_FILTER` printed; GitHub lists them oldest first. */
export function summaryComment(listed: string): SummaryComment | null {
  let found: SummaryComment | null = null;
  for (const line of listed.split("\n").filter(Boolean)) {
    const { id, body } = JSON.parse(line);
    if (typeof id === "number" && typeof body === "string" && body.startsWith(SUMMARY_MARKER)) found = { id, body };
  }
  return found;
}

function previousRound(body: string): number {
  const record = body.split("\n")[1]?.trimEnd().match(RECORD)?.[1];
  if (record === undefined) return 0;
  try {
    const { round } = JSON.parse(record);
    return Number.isInteger(round) && round > 0 ? round : 0;
  } catch {
    return 0;
  }
}

// The poster writes a counted line only in a full round's own block. Copied into a later round,
// one would read as the bot's own whoever edited it in between, so none is carried over.
function fullPass(body: string): string[] {
  const start = body.indexOf(FULL_OPEN);
  const end = body.indexOf(FULL_CLOSE, start);
  if (start === -1 || end === -1) return [];
  return body
    .slice(start, end + FULL_CLOSE.length)
    .split("\n")
    .filter((line) => !line.includes("<!-- review-counted:"));
}

export interface Round {
  heading: string;
  lines: string[];
  runUrl: string;
  sha: string;
  at: Date;
  /**
   * Why the round is no full verdict (a quick or area-restricted pass, or a
   * round without one), which leaves the last full verdict in place.
   */
  notFull: "partial" | "no verdict" | null;
  /** The hidden line of a full verdict: see `countedLine`. */
  counted?: string;
}

export function summaryBody(previous: string | null, round: Round): string {
  const number = previousRound(previous ?? "") + 1;
  const record = { sha: round.sha, round: number, at: round.at.toISOString().replace(/\.\d+Z$/, "Z") };
  const on = round.sha ? ` on \`${round.sha.slice(0, 7)}\`` : "";
  const block = [
    // A finding can quote anything, and a marker of this comment in one would
    // end the region a later partial pass reads back: a zero-width space after
    // `<!` leaves the text as it read and opens no HTML comment.
    ...round.lines.map((line) => line.replaceAll("<!--", "<!\u200b--")),
    "",
    `<sub>Round ${number}${on} · [review run](${round.runUrl})</sub>`,
  ];
  return [
    SUMMARY_MARKER,
    `<!-- review-round:${JSON.stringify(record)} -->`,
    round.heading,
    "",
    ...(round.notFull
      ? [`### Latest pass (${round.notFull})`, "", ...block, "", ...fullPass(previous ?? "")]
      : [FULL_OPEN, ...block, ...(round.counted ? [round.counted] : []), FULL_CLOSE]),
  ].join("\n");
}
