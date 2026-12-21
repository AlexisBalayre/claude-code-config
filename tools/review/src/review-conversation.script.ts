import { execFileSync } from "node:child_process";
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { z } from "zod";

/**
 * Writes the PR's conversation as JSON lines, for the model, whose lock denies
 * reading it: comments, reviews, and review threads with their resolved state,
 * which `gh pr view` does not report. One object a line, so no body can pass for
 * another author or association. A failed read leaves the review without it.
 */

const MAX_BYTES = 64_000;
const MAX_BODY = 4_000;

const QUERY = `query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      author { login }
      comments(last: 100) { totalCount nodes { ...said } }
      reviews(last: 50) { totalCount nodes { state ...said } }
      reviewThreads(last: 100) {
        totalCount
        nodes { isResolved isOutdated path line originalLine comments(first: 20) { totalCount nodes { ...said } } }
      }
    }
  }
}
fragment said on Comment { author { login } authorAssociation includesCreatedEdit createdAt body }`;

const author = z.object({ login: z.string() }).nullable();
const message = z.object({
  author,
  authorAssociation: z.string(),
  includesCreatedEdit: z.boolean(),
  createdAt: z.string(),
  body: z.string(),
});
const connection = <T extends z.ZodType>(node: T) => z.object({ totalCount: z.number(), nodes: z.array(node) });
const thread = z.object({
  isResolved: z.boolean(),
  isOutdated: z.boolean(),
  path: z.string(),
  line: z.number().nullable(),
  originalLine: z.number().nullable(),
  comments: connection(message),
});
const response = z.object({
  data: z.object({
    repository: z.object({
      pullRequest: z.object({
        author,
        comments: connection(message),
        reviews: connection(message.extend({ state: z.string() })),
        reviewThreads: connection(thread),
      }),
    }),
  }),
});

function said({ author, body, ...rest }: z.infer<typeof message>) {
  return {
    author: author?.login ?? null,
    ...rest,
    body: body.length > MAX_BODY ? `${body.slice(0, MAX_BODY)} [cut]` : body,
  };
}

// `JSON.stringify` leaves these two raw, and a reader may break a line on them.
function jsonLine(value: unknown): string {
  return JSON.stringify(value).replace(/[\u2028\u2029]/g, (mark) => `\\u${mark.charCodeAt(0).toString(16)}`);
}

interface Entry {
  at: string;
  /** Holds the owner's word, which the size cap keeps first. */
  owner: boolean;
  text: string;
}

function entry(value: object, messages: z.infer<typeof message>[]): Entry {
  return {
    at: messages[0]?.createdAt ?? "",
    owner: messages.some((one) => one.authorAssociation === "OWNER"),
    text: jsonLine(value),
  };
}

function render(raw: unknown, number: number): string {
  const pr = response.parse(raw).data.repository.pullRequest;
  const entries = [
    ...pr.comments.nodes.map((comment) => entry({ kind: "comment", ...said(comment) }, [comment])),
    ...pr.reviews.nodes
      // The empty review that only carries inline comments, which the threads hold.
      .filter((review) => review.body !== "" || review.state !== "COMMENTED")
      .map((review) => entry({ kind: "review", ...said(review), state: review.state }, [review])),
    ...pr.reviewThreads.nodes.map((one) =>
      entry(
        {
          kind: "thread",
          resolved: one.isResolved,
          outdated: one.isOutdated,
          path: one.path,
          line: one.line ?? one.originalLine,
          unread: one.comments.totalCount - one.comments.nodes.length,
          comments: one.comments.nodes.map(said),
        },
        one.comments.nodes,
      ),
    ),
  ];

  let room = MAX_BYTES;
  const kept = [...entries]
    .sort((a, b) => Number(b.owner) - Number(a.owner) || b.at.localeCompare(a.at))
    .filter(({ text }) => {
      const size = Buffer.byteLength(text) + 1;
      if (size > room) return false;
      room -= size;
      return true;
    })
    .sort((a, b) => a.at.localeCompare(b.at));

  const unfetched = [pr.comments, pr.reviews, pr.reviewThreads].reduce(
    (sum, { totalCount, nodes }) => sum + totalCount - nodes.length,
    0,
  );
  const header = jsonLine({
    kind: "pull request",
    number,
    author: pr.author?.login ?? null,
    omitted: unfetched + entries.length - kept.length,
  });
  return `${[header, ...kept.map(({ text }) => text)].join("\n")}\n`;
}

function main(): void {
  const number = Number(process.env.REVIEW_PR_NUMBER);
  const [owner, name] = (process.env.GITHUB_REPOSITORY ?? "").split("/");
  try {
    const raw = execFileSync(
      "gh",
      ["api", "graphql", "-f", `query=${QUERY}`, "-f", `owner=${owner}`, "-f", `name=${name}`, "-F", `number=${number}`],
      { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
    );
    const output = process.env.REVIEW_CONVERSATION_OUTPUT ?? "conversation.jsonl";
    mkdirSync(dirname(output), { recursive: true });
    writeFileSync(output, render(JSON.parse(raw), number));
    appendFileSync(process.env.GITHUB_OUTPUT ?? "preflight-output.txt", "conversation=true\n");
  } catch (error) {
    const why = error instanceof Error ? error.message.split("\n")[0] : String(error);
    process.stdout.write(`::warning::could not read the PR's conversation (${why}); reviewing without it\n`);
  }
}

main();
