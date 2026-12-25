import { execFileSync } from "node:child_process";
import { z } from "zod";
import { findingId, listedLogins, MAX_COMMENTS, newestMarked, ruledAmong } from "./dislikes.utils";
import { storedRecords } from "./prior-records.utils";
import { dislikeRecordSchema, reviewerAreaSchema, type ReviewerArea } from "./review-metrics.schemas";

/**
 * Records the 👎 a login in `REVIEW_DISLIKE_LOGINS` left on a finding of a closed or merged PR,
 * one file per comment on `ci/review-metrics`. No later round reads such a PR's findings for
 * their own sake, and GitHub sends no event for a reaction: the workflow runs this on a schedule.
 * A file already there is left as it is.
 */

const BRANCH = "ci/review-metrics";
const TEXT_CAP = 2000;
const PUT_ATTEMPTS = 5;

// Only an important is posted: a nit can share its file and description.
const postedSchema = z.object({
  file: z.string().nullable(),
  description: z.string(),
  area: reviewerAreaSchema,
  tag: z.literal("important"),
});

const warn = (message: string) => process.stdout.write(`::warning::${message}\n`);

/** The script runs from a copy of the tooling: the metrics branch is in the workspace's clone. */
function git(...args: string[]): string {
  const maxBuffer = 256 * 1024 * 1024;
  return execFileSync("git", args, { cwd: process.env.GITHUB_WORKSPACE, encoding: "utf8", maxBuffer, stdio: "pipe" });
}

/** The one area the PR's run records give the finding a comment marks; null when they name none or more than one. */
function areaOf(prNumber: number, id: string): ReviewerArea | null {
  const areas = new Set(
    storedRecords(String(prNumber), git, warn).flatMap(({ record }) =>
      (Array.isArray(record.findings) ? record.findings : []).flatMap((finding: unknown) => {
        const { data } = postedSchema.safeParse(finding);
        return data && findingId(data.file, data.description) === id ? [data.area] : [];
      }),
    ),
  );
  const [area] = areas;
  return areas.size === 1 ? area! : null;
}

function gh(args: string[], input?: string): string {
  const maxBuffer = 256 * 1024 * 1024;
  return execFileSync("gh", args, { encoding: "utf8", input, maxBuffer, stdio: "pipe" });
}

const notFound = (error: unknown) => String((error as { stderr?: unknown }).stderr).includes("HTTP 404");

/** The listed logins, none without a profile. Any other failure to read it fails the run. */
function logins(repository: string): string[] {
  try {
    return listedLogins(repository, gh);
  } catch (error) {
    if (notFound(error)) return [];
    throw error;
  }
}

function persisted(endpoint: string): boolean {
  try {
    gh(["api", `${endpoint}?ref=${BRANCH}`, "--jq", ".sha"]);
    return true;
  } catch (error) {
    if (notFound(error)) return false;
    throw error;
  }
}

/** The contents API, not a git push: GitHub signs its commits. Concurrent appends 409. */
function append(endpoint: string, message: string, content: string): void {
  const body = JSON.stringify({ message, branch: BRANCH, content: Buffer.from(content).toString("base64") });
  for (let attempt = 1; ; attempt++) {
    try {
      gh(["api", "-X", "PUT", endpoint, "--input", "-"], body);
      return;
    } catch (error) {
      // A write can land and lose its response: each retry would then be refused.
      try {
        if (persisted(endpoint)) return;
      } catch {
        // Unreadable: try the write again, and report its own error.
      }
      if (attempt === PUT_ATTEMPTS) throw error;
      execFileSync("sleep", [String(attempt)]);
    }
  }
}

function main(repository: string): void {
  const listed = logins(repository);
  if (listed.length === 0) {
    process.stdout.write("REVIEW_DISLIKE_LOGINS is unset: nothing to record\n");
    return;
  }
  const { marked, truncated } = newestMarked(repository, gh);
  if (truncated) warn(`only the newest ${MAX_COMMENTS} review comments were read`);
  let recorded = 0;
  for (const { comment, node, by } of ruledAmong(marked, listed, gh)) {
    const { state, closedAt } = node.pullRequest;
    if (state === "OPEN") continue;
    const endpoint = `repos/${repository}/contents/dislikes/${comment.comment_id}.json`;
    if (persisted(endpoint)) continue;
    const area = areaOf(comment.pr_number, comment.id);
    if (area === null) warn(`no reviewer area for comment ${comment.comment_id}`);
    const record = dislikeRecordSchema.parse({
      schema_version: 1,
      timestamp: new Date().toISOString(),
      repository,
      pr_number: comment.pr_number,
      pr_state: state,
      pr_closed_at: closedAt,
      comment_id: comment.comment_id,
      comment_url: node.url,
      file: node.path,
      finding_id: comment.id,
      area,
      fingerprint: comment.fp,
      text: node.body.split("\n").slice(1).join("\n").trim().slice(0, TEXT_CAP),
      disliked_by: by,
    });
    append(endpoint, `review-metrics: 👎 on comment ${comment.comment_id}`, `${JSON.stringify(record)}\n`);
    recorded++;
  }
  process.stdout.write(`recorded ${recorded} new 👎 on closed pull requests\n`);
}

const repository = process.env.GITHUB_REPOSITORY;
if (!repository) throw new Error("GITHUB_REPOSITORY is unset");
main(repository);
