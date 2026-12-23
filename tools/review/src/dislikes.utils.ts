import { createHash } from "node:crypto";
import { z } from "zod";
import { dislikeLogins } from "./opt-ins.utils";

/**
 * A 👎 on an inline finding, from a login in `REVIEW_DISLIKE_LOGINS`, rules it a false
 * positive: `ready-check` stops counting it and later rounds, on any PR, suppress it. The
 * poster writes the markers this reads, and `ready-check` reads them too.
 * Only a reaction rules: what validation refuted is posted with no marker. A round reads the
 * PR's own comments in full, and of the repository's only the newest `MAX_COMMENTS`.
 */

export type Gh = (args: string[], input?: string) => string;

const MARKER_PREFIX = "<!-- review-finding:";
const MARKER = /^<!-- review-finding:\{"id":"([0-9a-f]{32})"(?:,"fp":"([0-9a-f]{32})")?\} -->$/;

// 128 bits: a fingerprint is also made by whoever writes the line it covers, so a short one
// could be ground to collide with another finding's.
function hash(parts: (string | null)[]): string {
  return createHash("sha256").update(JSON.stringify(parts)).digest("hex").slice(0, 32);
}

/**
 * Names one finding from round to round: a carried entry keeps its file and description, and
 * the poster gives no two findings of a PR the same id.
 */
export function findingId(file: string | null, description: string | null): string {
  return hash([file, description]);
}

/**
 * The same defect on the same line of code, wherever the line moved: a later round or another
 * PR words it anew. Null without a rule or on a blank line. The caller gives a line only one
 * place in the file holds: the hash cannot tell two copies apart.
 */
export function fingerprint(file: string, rule: string | null, line: string): string | null {
  return rule && line.trim() ? hash([file, rule, line.trim()]) : null;
}

/** The hidden first line of an inline comment. */
export function findingMarker(id: string, fp: string | null): string {
  return `${MARKER_PREFIX}${JSON.stringify({ id, ...(fp ? { fp } : {}) })} -->`;
}

/**
 * The summary comment's hidden line: what the head's status counts, which `ready-check` reads.
 * It reads none written before a round that fell back to a review, hence `at`.
 */
export function countedLine(sha: string, ids: string[], at: Date): string {
  return `<!-- review-counted:${JSON.stringify({ sha, ids, at: at.toISOString().replace(/\.\d+Z$/, "Z") })} -->`;
}

/** An inline finding of the bot that a listed login gave a 👎. */
export interface Ruling {
  comment_id: number;
  pr_number: number;
  id: string;
  fp: string | null;
  /** Each marked comment with this id on its PR is ruled, as `ready-check` asks to drop the id. */
  unanimous: boolean;
}

// The first line only: a finding's text can quote a marker further down.
const MARKED = `.[] | select(.user.login == "github-actions[bot]" and (.body | startswith("${MARKER_PREFIX}"))) | {node: .node_id, comment_id: .id, pr_number: (.pull_request_url | split("/") | last | tonumber), down:.reactions["-1"], marker: (.body | split("\\n")[0] | rtrimstr("\\r"))}`;
const REACTORS =
  "query($ids:[ID!]!){nodes(ids:$ids){... on PullRequestReviewComment{editor{login} body path url pullRequest{state closedAt} reactions(content:THUMBS_DOWN,first:100){nodes{createdAt user{login}}}}}}";

const reactorsSchema = z.object({
  data: z.object({
    nodes: z.array(
      z.object({
        editor: z.object({ login: z.string() }).nullable(),
        body: z.string(),
        path: z.string(),
        url: z.string(),
        pullRequest: z.object({ state: z.enum(["OPEN", "CLOSED", "MERGED"]), closedAt: z.string().nullable() }),
        reactions: z.object({
          nodes: z.array(z.object({ createdAt: z.string(), user: z.object({ login: z.string() }).nullable() })),
        }),
      }),
    ),
  }),
});

const PAGE_SIZE = 100;
// A round's read of the repository's history must not grow with it: the job has a timeout.
const MAX_PAGES = 30;
export const MAX_COMMENTS = MAX_PAGES * PAGE_SIZE;

/** The listed lines, parsed, each comment once: two listings, or two pages of one, can hold it. */
function parseMarked(lines: string[]) {
  const listed = lines.map((line) => {
    const { marker, ...comment } = JSON.parse(line);
    const [, id, fp] = MARKER.exec(marker) ?? [];
    return { ...comment, id, fp: fp ?? null };
  });
  return [...new Map(listed.map((comment) => [comment.comment_id, comment])).values()];
}

/**
 * The marked lines of the repository's newest review comments, at most `MAX_COMMENTS` of them;
 * `truncated` when the last page read was full.
 */
export function newestMarked(repository: string, gh: Gh) {
  const lines: string[] = [];
  for (let page = 1; page <= MAX_PAGES; page++) {
    const query = `sort=created&direction=desc&per_page=${PAGE_SIZE}&page=${page}`;
    // The page's own length first: the filter drops comments, so its lines cannot tell a short page.
    const [length, ...found] = gh(["api", `repos/${repository}/pulls/comments?${query}`, "--jq", `length, (${MARKED})`])
      .split("\n")
      .filter(Boolean);
    lines.push(...found);
    if (Number(length) < PAGE_SIZE) return { marked: parseMarked(lines), truncated: false };
  }
  return { marked: parseMarked(lines), truncated: true };
}

/**
 * The marked comments a listed login gave a 👎, each with those reactions. A comment someone
 * other than the bot edited rules nothing. Throws when GitHub cannot be read.
 */
export function ruledAmong(marked: ReturnType<typeof parseMarked>, logins: string[], gh: Gh) {
  const candidates = marked.filter(({ down }) => down > 0);
  const found = [];
  for (let start = 0; start < candidates.length; start += 100) {
    const batch = candidates.slice(start, start + 100);
    const input = JSON.stringify({ query: REACTORS, variables: { ids: batch.map(({ node }) => node) } });
    const { nodes } = reactorsSchema.parse(JSON.parse(gh(["api", "graphql", "--input", "-"], input))).data;
    for (const [index, { node: _node, down: _down, ...comment }] of batch.entries()) {
      const node = nodes[index];
      const by = node.reactions.nodes.flatMap(({ createdAt, user }) =>
        user && logins.includes(user.login.toLowerCase()) ? [{ login: user.login, at: createdAt }] : [],
      );
      if (!comment.id || by.length === 0 || (node.editor && node.editor.login !== "github-actions")) continue;
      found.push({ comment, node, by });
    }
  }
  return found;
}

/** The logins listed in the default branch's profile: the contents API with no `ref`. */
export function listedLogins(repository: string, gh: Gh): string[] {
  const content = gh(["api", `repos/${repository}/contents/.claude/project.env`, "--jq", ".content"]);
  return dislikeLogins(Buffer.from(content, "base64").toString("utf8"));
}

/**
 * The findings a listed login ruled, and every marked one, ruled or not: those of the PR and of
 * the repository's newest comments. Throws when GitHub cannot be read.
 */
export function rulings(repository: string, prNumber: number, logins: string[], gh: Gh) {
  const newest = newestMarked(repository, gh);
  // The PR's own in full: one left unread could lend its id to a new finding, or make a ruling unanimous.
  const comments = `repos/${repository}/pulls/${prNumber}/comments?per_page=${PAGE_SIZE}`;
  const own = gh(["api", "--paginate", comments, "--jq", MARKED]);
  const listed = [...newest.marked, ...parseMarked(own.split("\n").filter(Boolean))];
  const marked = [...new Map(listed.map((comment) => [comment.comment_id, comment])).values()];
  const found: Omit<Ruling, "unanimous">[] = ruledAmong(marked, logins, gh).map(({ comment }) => comment);
  const key = ({ pr_number, id }: { pr_number: number; id?: string }) => `${pr_number} ${id}`;
  const ruledComments = new Set(found.map(({ comment_id }) => comment_id));
  const open = new Set(marked.filter(({ comment_id }) => !ruledComments.has(comment_id)).map(key));
  const ruled: Ruling[] = found.map((ruling) => ({ ...ruling, unanimous: !open.has(key(ruling)) }));
  return { ruled, marked, truncated: newest.truncated };
}
