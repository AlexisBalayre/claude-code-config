import { execFileSync } from "node:child_process";
import { appendFileSync, writeFileSync } from "node:fs";
import { commentableLines, resolveAnchor, touchesDiff, trueLine } from "./diff-anchor.utils";
import { positiveInt } from "./preflight.utils";
import { replayOnTrunk } from "./rebase-only.utils";
import { bodyLines, commentBody, DEFAULT_MAX_MINORS, openPriors, outcomeDescription } from "./review-body.utils";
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
    if (result.success) return result.data;
    warn(`structured output did not match the schema: ${result.error.message}`);
  } catch {
    warn("structured output was not valid JSON");
  }
  return null;
}

interface AnchoredComment {
  path: string;
  line: number;
  side: "RIGHT";
  body: string;
  finding: Finding;
}

function fileDiff(from: string, file: string): string | null {
  try {
    // `top` anchors the pathspec at the repo root: run from the package directory
    // (tests, a local run), a plain repo-relative path would match nothing and
    // quietly send every finding to the summary instead of the diff. `literal`
    // keeps a name such as `:x` from reading as pathspec magic for another file.
    // Two-dot from a resolved commit, never three-dot from `origin/main`,
    // which the action's depth-1 base fetch grafts parentless.
    // The model has had the checkout by now, and this runs with the job's
    // token: nothing the head or the model could have configured may run a
    // command here (fsmonitor, hooks, an external diff or a textconv driver),
    // nor a lazy fetch through a rewritten remote: the diff reads local commits.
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
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        // The head's .gitattributes can mark a file -diff, which prints no hunks.
        "--text",
        "--no-color",
        `${from}..HEAD`,
        "--unified=0",
        "--",
        `:(top,literal)${file}`,
      ],
      { encoding: "utf8", cwd: process.env.GITHUB_WORKSPACE, env: { ...process.env, GIT_NO_LAZY_FETCH: "1", GIT_ALLOW_PROTOCOL: "none" } },
    );
  } catch {
    warn(`could not diff ${file}`);
    return null;
  }
}

function git(...args: string[]): string {
  return execFileSync("git", args, { encoding: "utf8", cwd: process.env.GITHUB_WORKSPACE }).trim();
}

/**
 * What the delta of a delta-blocking full round starts from: the prior head the
 * preflight named, replayed onto the merge base when a merge came after it.
 * Null, so that everything blocks, on every other round and on any doubt.
 */
function deltaStart(mergeBase: string): string | null {
  const prior = process.env.REVIEW_DELTA_BASE ?? "";
  if (!mergeBase || !/^[0-9a-f]{40}$/.test(prior)) return null;
  try {
    if (git("rev-list", `${prior}..HEAD`, "--merges") === "") return prior;
  } catch {
    return null;
  }
  return replayOnTrunk({ cwd: process.env.GITHUB_WORKSPACE, baseRef: process.env.BASE_REF ?? "", prior, mergeBase });
}

/** Whether a finding is on code the delta left alone, so an earlier round read it. */
function outsideDelta(from: string, finding: Finding): boolean {
  if (!finding.file) return false;
  try {
    // A path the head does not have would diff as empty, and read as untouched.
    git("cat-file", "-e", `HEAD:${finding.file}`);
  } catch {
    return false;
  }
  const diff = fileDiff(from, finding.file);
  return diff !== null && !touchesDiff(finding.line, diff);
}

function prepare(summary: ReviewSummary, mergeBase: string) {
  const anchored: AnchoredComment[] = [];
  const unanchored: Finding[] = [];
  const from = deltaStart(mergeBase);
  // A security important blocks wherever it is.
  const earlier = new Set(
    from === null
      ? []
      : summary.findings.filter(
          (finding) => !(finding.tag === "important" && finding.area === "security") && outsideDelta(from, finding),
        ),
  );
  for (const finding of summary.findings.filter((candidate) => candidate.tag === "important" && !earlier.has(candidate))) {
    const target = trueLine(finding.line);
    const anchor =
      finding.file && target !== null
        ? resolveAnchor(commentableLines(fileDiff(mergeBase, finding.file) ?? ""), target)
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
  return { anchored, unanchored, earlier };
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
function setCommitStatus(repository: string, sha: string, state: "success" | "failure", description: string): void {
  const runUrl = `https://github.com/${repository}/actions/runs/${process.env.GITHUB_RUN_ID ?? ""}`;
  try {
    gh(
      ["api", "--method", "POST", `repos/${repository}/statuses/${sha}`, "--input", "-"],
      JSON.stringify({ state, context: "claude-review", description, target_url: runUrl }),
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
  const summary =
    stepOutcome === "" || stepOutcome === "success" ? parseSummary(env.REVIEW_STRUCTURED_OUTPUT ?? "") : null;
  const noVerdict = noVerdictReason(summary, stepOutcome);
  // A round with no verdict asks for a re-run, which raises any findings it
  // carries again, so anchoring them now would put each one on the diff twice.
  const { anchored, unanchored, earlier } =
    summary && !noVerdict
      ? prepare(summary, env.REVIEW_MERGE_BASE ?? "")
      : { anchored: [], unanchored: [], earlier: new Set<Finding>() };

  const runUrl = `https://github.com/${repository}/actions/runs/${runId}`;
  const body = (findings: Finding[], anchoredCount: number) =>
    [
      REVIEW_HEADING,
      "",
      ...bodyLines(summary, noVerdict, findings, anchoredCount, positiveInt(env.REVIEW_MAX_MINORS, DEFAULT_MAX_MINORS), earlier),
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
      else if (failure) setCommitStatus(repository, sha, "failure", failure);
      else setCommitStatus(repository, sha, "success", outcome);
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
    // Indexes into the record's findings. Only a posted review has told the
    // author about them, so an unposted one leaves them blocking.
    const notBlocking = (reviewPosted ? (summary?.findings ?? []) : []).flatMap((finding, index) =>
      finding.tag === "important" && earlier.has(finding) ? [index] : [],
    );
    const record = postedRecordSchema.parse({ comments_posted: posted, not_blocking: notBlocking });
    writeFileSync(output, `${JSON.stringify(record, null, 2)}\n`);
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
