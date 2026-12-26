/**
 * A stand-in for `gh api graphql` on one PR, answering from `response.json` beside it and adding its
 * arguments to `args` there. It bounds the reviews as GitHub does: `last: N` gives the newest N,
 * `first: N` the oldest N, and a paginated query 100 a page, past the first only when the query
 * passes the cursor on. A PR whose
 * `reviews` is null fails the paginated read.
 */
export const GH_PR_GRAPHQL = `#!/usr/bin/env node
const { appendFileSync, readFileSync } = require("node:fs");
const { join } = require("node:path");
const args = process.argv.slice(2);
appendFileSync(join(__dirname, "args"), args.map((arg) => arg + "\\n").join(""));
const response = JSON.parse(readFileSync(join(__dirname, "response.json"), "utf8"));
if (response === null) process.exit(1);
const query = args.find((arg) => arg.startsWith("query="));
const pr = response.data.repository.pullRequest;
if (!args.includes("--paginate")) {
  const last = /reviews\\(last: (\\d+)\\)/.exec(query);
  if (last) pr.reviews.nodes = pr.reviews.nodes.slice(-Number(last[1]));
  const first = /reviews\\(first: (\\d+)/.exec(query);
  if (first && pr.reviews) pr.reviews.nodes = pr.reviews.nodes.slice(0, Number(first[1]));
  process.stdout.write(JSON.stringify(response));
} else {
  if (!pr.reviews) process.exit(1);
  const follows = query.includes("after: $endCursor") && query.includes("pageInfo { hasNextPage endCursor }");
  const { nodes } = pr.reviews;
  const pages = [];
  for (let at = 0; at === 0 || (follows && at < nodes.length); at += 100) {
    pages.push({ data: { repository: { pullRequest: { reviews: { nodes: nodes.slice(at, at + 100) } } } } });
  }
  process.stdout.write(args.includes("--slurp") ? JSON.stringify(pages) : pages.map((page) => JSON.stringify(page)).join("\\n"));
}
`;
