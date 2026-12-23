import { z } from "zod";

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

export type Impact = "low" | "medium" | "high";

/** What one round's own verdict counted; `score` is null when the model judged none. */
export interface Tally {
  score: number | null;
  impact: Impact | null;
  /** The importants the `claude-review` status counts: every one of them blocks. */
  important: number;
  minor: number;
  refuted: number;
}

/** The model's score when it is a score, else null: a bad one must not cost the round its verdict. */
export function judgedScore(value: number | null | undefined): number | null {
  return typeof value === "number" && Number.isInteger(value) && value >= 1 && value <= 5 ? value : null;
}

/** A blocking finding holds any score to 3. */
export function heldScore(score: number, blocking: number): number {
  return blocking > 0 ? Math.min(score, 3) : score;
}

const count = z.number().int().nonnegative();
const commit = z.string().regex(/^[0-9a-f]*$/);
const stateSchema = z.object({
  score: z
    .object({
      value: z.number().int().min(1).max(5),
      impact: z.enum(["low", "medium", "high"]).nullable(),
      round: count,
      sha: commit,
    })
    .nullable(),
  counts: z.object({ important: count, minor: count, refuted: count }).nullable(),
  /** The last head a full round judged. */
  head: commit,
});
type State = z.infer<typeof stateSchema>;

// Read from this line number alone: all model and author text renders further down,
// so none of it can set the score a later round carries.
const STATE_LINE = 3;
const STATE = /^<!-- review-score:(\{[^<>\n]*\}) -->$/;

function previousState(body: string): State {
  const raw = body.split("\n")[STATE_LINE]?.trimEnd().match(STATE)?.[1];
  try {
    const state = stateSchema.safeParse(JSON.parse(raw ?? ""));
    if (state.success) return state.data;
  } catch {
    // No state line, as before the first scored comment.
  }
  return { score: null, counts: null, head: "" };
}

function nextState(previous: State, round: Round, number: number): State {
  const tally = round.tally;
  if (!tally) return previous;
  const { important, minor, refuted } = tally;
  if (round.notFull === "partial") {
    const counts = previous.counts
      ? { ...previous.counts, important: Math.max(previous.counts.important, important) }
      : { important, minor, refuted };
    return { ...previous, counts };
  }
  const judged =
    tally.score === null ? previous.score : { value: tally.score, impact: tally.impact, round: number, sha: round.sha };
  const score = judged && { ...judged, value: heldScore(judged.value, important) };
  return { score, counts: { important, minor, refuted }, head: round.sha };
}

const IMPACT = { low: "Low", medium: "Medium", high: "High" } as const;

function verdictPhrase(score: number, blocking: number): string {
  if (blocking > 0) return score <= 2 ? "do not merge as it stands" : "merge after the blocking findings are fixed";
  return score <= 3 ? "review the risk before merging" : "safe to merge";
}

/** The state line, then the score and verdict a reader sees first. */
function header(state: State, round: Round, number: number): string[] {
  const { score, counts, head } = state;
  const blocking = counts?.important ?? 0;
  // A round with no full verdict of its own says nothing of a head no full round judged.
  const unreviewed = round.notFull !== null && (!round.tally || !round.sha || head !== round.sha);
  const notReviewed = unreviewed && (!round.tally || blocking === 0);
  const value = score && heldScore(score.value, blocking);
  let title = "not yet scored";
  if (score) {
    const from = score.round === number ? "" : "carried from ";
    const on = score.sha ? ` on \`${score.sha.slice(0, 7)}\`` : "";
    title = `${value}/5 (${from}round ${score.round}${on})`;
  }
  const phrase = notReviewed ? "not reviewed at this head" : value && verdictPhrase(value, blocking);
  const tag = score?.impact ? `**[${IMPACT[score.impact]} impact]** ` : "";
  const tallies = counts ? `${counts.important} important · ${counts.minor} minor · ${counts.refuted} refuted` : "";
  return [
    `<!-- review-score:${JSON.stringify(state)} -->`,
    "",
    `### Confidence score: ${title}`,
    "",
    `${tag}${[phrase, tallies].filter(Boolean).join(" · ")}`,
  ];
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
  /** Null for a round with no verdict; left out, the comment opens with no score header. */
  tally?: Tally | null;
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
    ...(round.tally === undefined ? [] : header(nextState(previousState(previous ?? ""), round, number), round, number)),
    "",
    ...(round.notFull
      ? [`### Latest pass (${round.notFull})`, "", ...block, "", ...fullPass(previous ?? "")]
      : [FULL_OPEN, ...block, ...(round.counted ? [round.counted] : []), FULL_CLOSE]),
  ].join("\n");
}
