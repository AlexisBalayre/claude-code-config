import { createHash } from "node:crypto";
import { z } from "zod";
import { dislikeLogins } from "./opt-ins.utils";

/**
 * A 👎 on an inline finding, from a login in `REVIEW_DISLIKE_LOGINS`, rules it a false
 * positive: `ready-check` stops counting it and later rounds, on any PR, suppress it. The
 * poster writes the markers this reads, and `tools/hooks-rs/src/ready_check.rs` reads them too.
 * Only a reaction rules: what validation refuted is posted with no marker.
 */

export type Gh = (args: string[], input?: string) => string;

const MARKER_PREFIX = "<!-- review-finding:";
const MARKER = /^<!-- review-finding:\{"id":"([0-9a-f]{16})"(?:,"fp":"([0-9a-f]{16})")?\} -->$/;

function hash(parts: (string | null)[]): string {
  return createHash("sha256").update(JSON.stringify(parts)).digest("hex").slice(0, 16);
}

/** Names one finding from round to round: a carried entry keeps its file and description. */
export function findingId(file: string | null, description: string | null): string {
  return hash([file, description]);
}

/**
 * The same defect on the same line of code, wherever the line moved: a later round or another
 * PR words it anew. Null without a rule or a line to tell it by.
 */
export function fingerprint(file: string, rule: string | null, line: string): string | null {
  return rule && line.trim() ? hash([file, rule, line.trim()]) : null;
}

/** The hidden first line of an inline comment. */
export function findingMarker(id: string, fp: string | null): string {
  return `${MARKER_PREFIX}${JSON.stringify({ id, ...(fp ? { fp } : {}) })} -->`;
}

/** The summary comment's hidden line: what the head's status counts, which `ready-check` reads. */
export function countedLine(sha: string, ids: string[]): string {
  return `<!-- review-counted:${JSON.stringify({ sha, ids })} -->`;
}

/** The listed logins, from the default branch's profile: the contents API with no `ref`. */
export function defaultDislikeLogins(repository: string, gh: Gh): string[] {
  const content = gh(["api", `repos/${repository}/contents/.claude/project.env`, "--jq", ".content"]);
  return dislikeLogins(Buffer.from(content, "base64").toString("utf8"));
}

/** An inline finding of the bot that a listed login gave a 👎. */
export interface Ruling {
  comment_id: number;
  pr_number: number;
  path: string;
  url: string;
  id: string;
  fp: string | null;
  logins: string[];
}

// The first line only: a finding's text can quote a marker further down.
const CANDIDATES = `.[] | select(.user.login == "github-actions[bot]" and (.body | startswith("${MARKER_PREFIX}")) and .reactions["-1"] > 0) | {node: .node_id, comment_id: .id, pr_number: (.pull_request_url | split("/") | last | tonumber), path, url: .html_url, marker: (.body | split("\\n")[0] | rtrimstr("\\r"))}`;
const REACTORS =
  "query($ids:[ID!]!){nodes(ids:$ids){... on PullRequestReviewComment{editor{login} reactions(content:THUMBS_DOWN,first:100){nodes{user{login}}}}}}";

const reactorsSchema = z.object({
  data: z.object({
    nodes: z.array(
      z.object({
        editor: z.object({ login: z.string() }).nullable(),
        reactions: z.object({ nodes: z.array(z.object({ user: z.object({ login: z.string() }).nullable() })) }),
      }),
    ),
  }),
});

/**
 * Every finding of the repository ruled by a listed login. A comment someone other than the bot
 * edited rules nothing. Throws when GitHub cannot be read.
 */
export function rulings(repository: string, logins: string[], gh: Gh): Ruling[] {
  const listed = gh(["api", "--paginate", `repos/${repository}/pulls/comments?per_page=100`, "--jq", CANDIDATES]);
  const candidates = listed
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const found: Ruling[] = [];
  for (let start = 0; start < candidates.length; start += 100) {
    const batch = candidates.slice(start, start + 100);
    const input = JSON.stringify({ query: REACTORS, variables: { ids: batch.map(({ node }) => node) } });
    const { nodes } = reactorsSchema.parse(JSON.parse(gh(["api", "graphql", "--input", "-"], input))).data;
    for (const [index, { node: _node, marker, ...comment }] of batch.entries()) {
      const { editor, reactions } = nodes[index];
      const ruled = reactions.nodes.flatMap(({ user }) =>
        user && logins.includes(user.login.toLowerCase()) ? [user.login] : [],
      );
      const [, id, fp] = MARKER.exec(marker) ?? [];
      if (!id || ruled.length === 0 || (editor && editor.login !== "github-actions")) continue;
      found.push({ ...comment, id, fp: fp ?? null, logins: ruled });
    }
  }
  return found;
}
