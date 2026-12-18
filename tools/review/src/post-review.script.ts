import { execFileSync } from "node:child_process";
import { appendFileSync, writeFileSync } from "node:fs";
import { commentableLines, resolveAnchor, trueLine } from "./diff-anchor.utils";
import { carryOwnerCuts, standingMarkers } from "./owner-cut.utils";
import { positiveInt } from "./preflight.utils";
import { storedRecords } from "./prior-records.utils";
import { verdictLink } from "./rebase-only.utils";
import {
  bodyLines,
  commentBody,
  DEFAULT_MAX_MINORS,
  mergeDuplicateFindings,
  openPriors,
  outcomeDescription,
} from "./review-body.utils";
import { noVerdictReason } from "./review-completeness.utils";
import { type Finding, postedRecordSchema, type ReviewSummary, reviewSummarySchema } from "./review-metrics.schemas";

/**
 * Writes the round's verdict to the pull request. By design this is the
 * review's only writer: the model reports findings and never touches GitHub, so
 * a run that halts at a gate, loses a command to a permission prompt, or dies
 * mid-flight cannot leave an untouched PR that reads as a clean review (a
 * failure mode this design exists to prevent). Every round leaves
 * one review: the important findings anchored to the code, a clean bill, or the
 * reason there is neither. It also pins a `claude-review` commit status to the
 * head SHA, so an unreviewed diff is visible on the PR's check list
 * rather than only in the Actions tab.
 */

const REVIEW_HEADING = "## Claude code review";

function warn(message: string): void {
  process.stdout.write(`::warning::${message}\n`);
}

// The workflow runs this from the tooling copy, never the PR checkout, so git
// and gh are pointed back at the checkout; unset (tests, a local run), they
// inherit the working directory.
function gh(args: string[], input?: string): string {
  return execFileSync("gh", args, { encoding: "utf8", input, cwd: process.env.GITHUB_WORKSPACE });
}

function parseSummary(raw: string): ReviewSummary | null {
  if (!raw.trim()) return null;
  try {
    const result = reviewSummarySchema.safeParse(JSON.parse(raw));
    if (result.success) return { ...result.data, findings: mergeDuplicateFindings(result.data.findings) };
    warn(`structured output did not match the schema: ${result.error.message}`);
  } catch {
    warn("structured output was not valid JSON");
  }
  return null;
}

/**
 * The model's record with the owner's cuts and overrules carried into it. A
 * conversation that cannot be read leaves the model's own list.
 */
function withOwnerCuts(summary: ReviewSummary, repository: string, prNumber: number): ReviewSummary {
  const git = (...args: string[]) => checkoutGit(args);
  try {
    const markers = standingMarkers(gh(["pr", "view", String(prNumber), "--repo", repository, "--json", "comments"]));
    const records = storedRecords(String(prNumber), git, warn).map(({ record }) => record);
    return { ...summary, prior_importants: carryOwnerCuts(summary.prior_importants, records, markers) };
  } catch {
    warn("could not read the owner's comments; keeping the model's prior importants");
    return summary;
  }
}

interface AnchoredComment {
  path: string;
  line: number;
  side: "RIGHT";
  body: string;
  finding: Finding;
}

// The model has had the checkout by now, and the poster runs with the job's
// token: nothing the head or the model could have configured may run a command
// here (fsmonitor, hooks, an external diff or a textconv driver), nor a lazy
// fetch through a rewritten remote: it reads local commits.
function checkoutGit(args: string[]): string {
  return execFileSync(
    "git",
    [
      "-c",
      "protocol.allow=never",
      "-c",
      "core.fsmonitor=",
      "-c",
      "core.hooksPath=/dev/null",
      "-c",
      "diff.external=",
      ...args,
    ],
    { encoding: "utf8", cwd: process.env.GITHUB_WORKSPACE, env: { ...process.env, GIT_NO_LAZY_FETCH: "1", GIT_ALLOW_PROTOCOL: "none" } },
  );
}

function fileDiff(mergeBase: string, file: string): string {
  try {
    // `:/` anchors the pathspec at the repo root: run from the package directory
    // (tests, a local run), a plain repo-relative path would match nothing and
    // quietly send every finding to the summary instead of the diff.
    // Two-dot from the resolved merge base, never three-dot from `origin/main`,
    // which the action's depth-1 base fetch grafts parentless.
    return checkoutGit([
      "diff",
      "--no-ext-diff",
      "--no-textconv",
      // The head's .gitattributes can mark a file -diff, which prints no hunks.
      "--text",
      "--no-color",
      `${mergeBase}..HEAD`,
      "--unified=0",
      "--",
      `:/${file}`,
    ]);
  } catch {
    warn(`could not diff ${file}; its findings go in the review body`);
    return "";
  }
}

function prepare(summary: ReviewSummary, mergeBase: string) {
  const anchored: AnchoredComment[] = [];
  const unanchored: Finding[] = [];
  for (const finding of summary.findings.filter((candidate) => candidate.tag === "important")) {
    const target = trueLine(finding.line);
    const anchor =
      finding.file && target !== null
        ? resolveAnchor(commentableLines(fileDiff(mergeBase, finding.file)), target)
        : null;
    if (finding.file === null || target === null || anchor === null) {
      unanchored.push(finding);
      continue;
    }
    anchored.push({
      path: finding.file,
      line: anchor,
      side: "RIGHT",
      body: commentBody(finding, anchor === target ? null : target),
      finding,
    });
  }
  return { anchored, unanchored };
}

function postReview(repository: string, prNumber: number, body: string, comments: AnchoredComment[]): void {
  gh(
    ["api", "--method", "POST", `repos/${repository}/pulls/${prNumber}/reviews`, "--input", "-"],
    JSON.stringify({
      event: "COMMENT",
      body,
      // Omitted rather than sent empty: a clean review is the commonest round, and
      // if the endpoint ever objected to a bare `comments: []` it would redden
      // every one of them.
      ...(comments.length > 0
        ? {
            comments: comments.map(({ path, line, side, body: text }) => ({ path, line, side, body: text })),
          }
        : {}),
    }),
  );
}

/**
 * The observable outcome: a status on the head SHA that a
 * cancelled, skipped, or dead run leaves red, visible on the PR itself. Not a
 * required check here, though an adopting repo may make it one; its own failure only warns,
 * because the review comment is the primary contract and this the signal.
 */
function setCommitStatus(
  repository: string,
  prNumber: number,
  sha: string,
  state: "success" | "failure",
  description: string,
): void {
  const link = verdictLink(repository, process.env.GITHUB_RUN_ID ?? "", prNumber);
  try {
    gh(
      ["api", "--method", "POST", `repos/${repository}/statuses/${sha}`, "--input", "-"],
      JSON.stringify({ state, context: "claude-review", description, target_url: link }),
    );
  } catch {
    warn("could not set the claude-review commit status");
  }
}

function postEach(repository: string, prNumber: number, commitSha: string, comments: AnchoredComment[]) {
  const rejected: Finding[] = [];
  let accepted = 0;
  for (const comment of comments) {
    try {
      gh(
        ["api", "--method", "POST", `repos/${repository}/pulls/${prNumber}/comments`, "--input", "-"],
        JSON.stringify({
          commit_id: commitSha,
          path: comment.path,
          line: comment.line,
          side: comment.side,
          body: comment.body,
        }),
      );
      accepted++;
    } catch {
      rejected.push(comment.finding);
    }
  }
  return { accepted, rejected };
}

function main(): void {
  const env = process.env;
  const repository = env.GITHUB_REPOSITORY ?? "";
  const runId = env.GITHUB_RUN_ID ?? "";
  const prRaw = env.REVIEW_PR_NUMBER ?? "";
  if (!repository || !runId || !/^\d+$/.test(prRaw)) {
    warn("repository, run id or PR number missing; cannot post the review");
    return;
  }
  const prNumber = Number.parseInt(prRaw, 10);

  // A failed action step often produces no structured output at all, but it can
  // also produce a stale or partial one; either way the run did not finish, so
  // its output is not a verdict to post.
  const stepOutcome = env.REVIEW_STEP_OUTCOME ?? "";
  const parsed =
    stepOutcome === "" || stepOutcome === "success" ? parseSummary(env.REVIEW_STRUCTURED_OUTPUT ?? "") : null;
  const noVerdict = noVerdictReason(parsed, stepOutcome, env.REVIEW_EXECUTION_FILE);
  const summary = parsed && !noVerdict ? withOwnerCuts(parsed, repository, prNumber) : parsed;
  // A round with no verdict asks for a re-run, which raises any findings it
  // carries again, so anchoring them now would put each one on the diff twice.
  const { anchored, unanchored } =
    summary && !noVerdict ? prepare(summary, env.REVIEW_MERGE_BASE ?? "") : { anchored: [], unanchored: [] };

  const runUrl = `https://github.com/${repository}/actions/runs/${runId}`;
  const body = (findings: Finding[], anchoredCount: number) =>
    [
      REVIEW_HEADING,
      "",
      ...bodyLines(summary, noVerdict, findings, anchoredCount, positiveInt(env.REVIEW_MAX_MINORS, DEFAULT_MAX_MINORS)),
      "",
      `<sub>[review run](${runUrl})</sub>`,
    ].join("\n");

  let posted = 0;
  let reviewPosted = false;
  try {
    try {
      postReview(repository, prNumber, body(unanchored, anchored.length), anchored);
      posted = anchored.length;
    } catch {
      // The reviews endpoint is all-or-nothing on positions, so one anchor GitHub
      // disagrees with (the head moved after our checkout) would cost every
      // comment. Individually, only the bad one is lost, and it lands in the body.
      warn("batch review post failed; falling back to individual comments");
      const { accepted, rejected } = postEach(repository, prNumber, env.REVIEW_COMMIT_SHA ?? "", anchored);
      posted = accepted;
      postReview(repository, prNumber, body([...unanchored, ...rejected], accepted), []);
    }
    reviewPosted = true;
    process.stdout.write(`posted a review on #${prNumber} with ${posted} inline comment(s)\n`);
  } finally {
    const importants = anchored.length + unanchored.length + (noVerdict ? 0 : openPriors(summary).length);
    const failure = noVerdict ?? (reviewPosted ? null : "the review could not be posted");
    // A quick or area-restricted pass is no merge signal, so it never sets the
    // status: that speaks for the head's full review alone. A partial success
    // would turn a failed full review green, a partial failure a passed one red.
    const partial = env.REVIEW_PARTIAL === "true";
    const sha = env.REVIEW_COMMIT_SHA ?? "";
    if (sha) {
      const outcome = outcomeDescription(importants);
      if (partial) process.stdout.write("partial pass; leaving the claude-review status to the full review\n");
      else if (failure) setCommitStatus(repository, prNumber, sha, "failure", failure);
      else setCommitStatus(repository, prNumber, sha, "success", outcome);
    } else {
      warn("no commit sha; skipping the claude-review status");
    }
    // The workflow puts this reaction on the `@claude review` comment; a local
    // run has no step to hand it to.
    if (env.GITHUB_OUTPUT) {
      const reaction = failure ? "confused" : importants > 0 ? "-1" : partial ? "+1" : "rocket";
      appendFileSync(env.GITHUB_OUTPUT, `reaction=${reaction}\n`);
    }
    const output = env.REVIEW_POSTED_OUTPUT ?? "posted.json";
    const handOff = postedRecordSchema.parse({
      comments_posted: posted,
      prior_importants: noVerdict ? undefined : summary?.prior_importants,
    });
    writeFileSync(output, `${JSON.stringify(handOff, null, 2)}\n`);
  }
  if (noVerdict) {
    process.stdout.write(`::error::${noVerdict}\n`);
    process.exitCode = 1;
  }
}

// ESM-native `require.main === module`; keeps unit-test imports side-effect free.
if (import.meta.url === `file://${process.argv[1]}`) {
  main();
}
