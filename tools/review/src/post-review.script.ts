import { execFileSync } from "node:child_process";
import { appendFileSync, writeFileSync } from "node:fs";
import { movedBaseDescription } from "./base-moved.utils";
import { addedLine, commentableLines, resolveAnchor, trueLine } from "./diff-anchor.utils";
import {
  countedLine,
  findingId,
  findingMarker,
  fingerprint,
  listedLogins,
  MAX_COMMENTS,
  type Ruling,
  rulings,
} from "./dislikes.utils";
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
  suppressedSection,
} from "./review-body.utils";
import { executionLog, noVerdictReason, verdictText } from "./review-completeness.utils";
import {
  type Finding,
  postedRecordSchema,
  type ReviewSummary,
  reviewSummarySchema,
  type SuppressedFinding,
} from "./review-metrics.schemas";
import {
  heldScore,
  judgedScore,
  type Round,
  SUMMARY_FILTER,
  summaryBody,
  summaryComment,
  type Tally,
} from "./summary-comment.utils";

/**
 * Writes the round's verdict to the pull request. By design this is the
 * review's only writer: the model reports findings and never touches GitHub, so
 * a run that halts at a gate, loses a command to a permission prompt, or dies
 * mid-flight cannot leave an untouched PR that reads as a clean review (a
 * failure mode this design exists to prevent). Every round writes
 * one summary comment, edited in place: what it found, a clean bill, or the
 * reason there is neither. A review is posted only to carry the inline comments
 * of the important findings, or the whole verdict when the comment cannot be
 * written. It also pins a `claude-review` commit status to the
 * head SHA, so an unreviewed diff is visible on the PR's check list
 * rather than only in the Actions tab.
 */

const REVIEW_HEADING = "## Claude code review";
// GitHub requires a body on a `COMMENT` review. It must not open with the
// heading, by which `ready-check` counts a review as a round.
const INLINE_REVIEW_BODY = "Important findings of this round, on the diff.";

function warn(message: string): void {
  process.stdout.write(`::warning::${message}\n`);
}

// The workflow runs this from the tooling copy, never the PR checkout, so git
// and gh are pointed back at the checkout; unset (tests, a local run), they
// inherit the working directory.
function gh(args: string[], input?: string): string {
  // The read of the PR's conversation, every body unfiltered, can outgrow the default buffer.
  const maxBuffer = 256 * 1024 * 1024;
  return execFileSync("gh", args, { encoding: "utf8", input, cwd: process.env.GITHUB_WORKSPACE, maxBuffer });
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
  /** The finding's line as the head has it, "" when the comment sits on another. */
  text: string;
}

/**
 * The repository's 👎 rulings, the ids the PR's marked comments hold and whether older comments
 * went unread, or null when `REVIEW_DISLIKE_LOGINS` is unset. A read that fails suppresses
 * nothing and knows no id.
 */
function readRulings(
  repository: string,
  prNumber: number,
): { ruled: Ruling[]; held: string[] | null; truncated: boolean } | null {
  let logins: string[];
  try {
    logins = listedLogins(repository, gh);
  } catch {
    warn("could not read REVIEW_DISLIKE_LOGINS; suppressing nothing");
    return null;
  }
  if (logins.length === 0) return null;
  try {
    const { ruled, marked, truncated } = rulings(repository, prNumber, logins, gh);
    const held = marked.flatMap(({ pr_number, id }) => (pr_number === prNumber && id ? [id] : []));
    return { ruled, held, truncated };
  } catch {
    warn("could not read the 👎 on earlier findings; suppressing nothing");
    return { ruled: [], held: null, truncated: false };
  }
}

/**
 * Gives each counted important an id no other finding of the PR has, so that equal ids are one
 * finding: a 👎 goes by the id, and `ready-check` takes off every counted entry of a ruled one.
 * An id that a marked comment, a carried entry or an earlier new finding holds is told apart in
 * the description, which later rounds copy; so is an open carried entry that repeats an earlier
 * one. This is where a new finding without a comment, one whose comment is rejected and a
 * carried one stay apart from a ruled comment. When the comments cannot be listed (`held` null),
 * the commit tells every new finding apart from them.
 */
function describeApart(summary: ReviewSummary, held: string[] | null, sha: string): ReviewSummary {
  const seen = new Set<string>();
  const prior_importants = summary.prior_importants.map((prior) => {
    if (prior.status !== "unresolved") return prior;
    let description = prior.description;
    for (let copy = 2; seen.has(findingId(prior.file, description)); copy++) {
      description = `${prior.description} (${copy})`;
    }
    seen.add(findingId(prior.file, description));
    return { ...prior, description };
  });
  const taken = new Set([
    ...(held ?? []),
    ...prior_importants.map(({ file, description }) => findingId(file, description)),
  ]);
  const findings = summary.findings.map((finding) => {
    if (finding.tag !== "important") return finding;
    const base = held ? finding.description : `${finding.description} (${sha.slice(0, 7)})`;
    let description = base;
    for (let copy = 2; taken.has(findingId(finding.file, description)); copy++) description = `${base} (${copy})`;
    taken.add(findingId(finding.file, description));
    return { ...finding, description };
  });
  return { ...summary, findings, prior_importants };
}

/** Whether the head's `file` holds `line`, indentation aside, once; false when it cannot be read. */
function onlyOnce(file: string, line: string): boolean {
  try {
    // `cat-file blob` runs none of the filters or textconv drivers the head could name.
    const lines = checkoutGit(["cat-file", "blob", `HEAD:${file}`]).split("\n");
    return lines.filter((other) => other.trim() === line.trim()).length === 1;
  } catch {
    return false;
  }
}

/**
 * Takes out the importants a ruling covers (a new one on the same line of code, a carried one
 * by the finding itself, each comment of it on this PR ruled) and marks the inline comments so
 * this round's can be ruled.
 */
function applyRulings(summary: ReviewSummary, comments: AnchoredComment[], ruled: Ruling[], prNumber: number) {
  const ids = new Set(
    ruled.filter(({ pr_number, unanimous }) => unanimous && pr_number === prNumber).map(({ id }) => id),
  );
  const fps = new Set(ruled.flatMap(({ fp }) => fp ?? []));
  const marked = comments.map((comment) => ({
    ...comment,
    fp:
      comment.text && onlyOnce(comment.path, comment.text)
        ? fingerprint(comment.path, comment.finding.rule, comment.text)
        : null,
  }));
  const found = new Set(marked.filter(({ fp }) => fp !== null && fps.has(fp)).map(({ finding }) => finding));
  const carried = new Set(openPriors(summary).filter(({ file, description }) => ids.has(findingId(file, description))));
  return {
    summary: {
      ...summary,
      findings: summary.findings.filter((finding) => !found.has(finding)),
      prior_importants: summary.prior_importants.filter((prior) => !carried.has(prior)),
    },
    anchored: marked
      .filter(({ finding }) => !found.has(finding))
      .map(({ fp, ...comment }) => ({
        ...comment,
        body: `${findingMarker(findingId(comment.finding.file, comment.finding.description), fp)}\n${comment.body}`,
      })),
    suppressed: [...found, ...carried].map(({ file, line, description }) => ({ file, line, description })),
  };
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
    const diff = finding.file && target !== null ? fileDiff(mergeBase, finding.file) : "";
    const anchor = target !== null ? resolveAnchor(commentableLines(diff), target) : null;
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
      text: anchor === target ? addedLine(diff, anchor) : "",
    });
  }
  return { anchored, unanchored };
}

/**
 * Posts a review on the reviewed commit: with no `commit_id` GitHub takes the pull request's newest,
 * which no reviewer read when a push landed during the run. A local run has no sha to send.
 */
function postReview(
  repository: string,
  prNumber: number,
  commitSha: string,
  body: string,
  comments: AnchoredComment[],
): void {
  gh(
    ["api", "--method", "POST", `repos/${repository}/pulls/${prNumber}/reviews`, "--input", "-"],
    JSON.stringify({
      event: "COMMENT",
      body,
      ...(commitSha ? { commit_id: commitSha } : {}),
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
 * Edits the pull request's summary comment, or creates it, also when the edit is
 * refused. Comments that cannot be listed throw: a second summary comment would
 * restart the round count.
 */
function writeSummary(repository: string, prNumber: number, round: Round): void {
  const comments = `repos/${repository}/issues/${prNumber}/comments`;
  const previous = summaryComment(gh(["api", "--paginate", comments, "--jq", SUMMARY_FILTER]));
  const input = JSON.stringify({ body: summaryBody(previous?.body ?? null, round) });
  if (previous) {
    try {
      gh(["api", "--method", "PATCH", `repos/${repository}/issues/comments/${previous.id}`, "--input", "-"], input);
      return;
    } catch {
      warn("could not edit the summary comment; posting a new one");
    }
  }
  gh(["api", "--method", "POST", comments, "--input", "-"], input);
}

/**
 * The observable outcome: a status on the head SHA that a
 * cancelled, skipped, or dead run leaves red, visible on the PR itself. Not a
 * required check here, though an adopting repo may make it one; its own failure only warns,
 * because the summary comment is the primary contract and this the signal.
 */
function setCommitStatus(
  repository: string,
  prNumber: number,
  sha: string,
  state: "success" | "failure" | "pending",
  description: string,
): void {
  const link = verdictLink(repository, process.env.GITHUB_RUN_ID ?? "", prNumber);
  const write = (written: typeof state | "pending", text: string) =>
    gh(
      ["api", "--method", "POST", `repos/${repository}/statuses/${sha}`, "--input", "-"],
      JSON.stringify({ state: written, context: "claude-review", description: text, target_url: link }),
    );
  const movedBase = () =>
    movedBaseDescription(process.env.REVIEW_BASE_REF ?? "", () =>
      gh(["pr", "view", String(prNumber), "--repo", repository, "--json", "baseRefName"]),
    );
  try {
    let moved = movedBase();
    if (moved === null) {
      write(state, description);
      // Read again: a retarget between the read and the write would leave the verdict standing.
      moved = movedBase();
    }
    if (moved !== null) write("pending", moved);
  } catch {
    warn("could not set the claude-review commit status");
  }
}

/**
 * A partial pass is no review of the head, so one with no `claude-review` status
 * is marked pending, and so is one whose status was posted for another PR. Any
 * other status keeps its reason, and one that cannot be read is left alone.
 */
function markUnreviewed(repository: string, prNumber: number, sha: string): void {
  let found = "";
  try {
    found = gh([
      "api",
      `repos/${repository}/commits/${sha}/status?per_page=100`,
      "--jq",
      // A link that names no PR is not known to be another's (an older copy of the tooling posts such).
      '[.statuses[] | select(.context == "claude-review") | .target_url // ""' +
        ` | select((test("[?]pr=[0-9]+$") | not) or endswith("?pr=${prNumber}"))] | length`,
    ]).trim();
  } catch {
    // Unreadable, like any other answer that is not a count.
  }
  if (found === "0") {
    setCommitStatus(repository, prNumber, sha, "pending", "Not reviewed: only a partial pass ran; comment @claude review for a full one");
  } else if (!/^\d+$/.test(found)) {
    warn("could not read the claude-review commit status; leaving it");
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
    stepOutcome === "" || stepOutcome === "success" ? parseSummary(verdictText(env.REVIEW_VERDICT_FILE)) : null;
  const noVerdict = noVerdictReason(parsed, stepOutcome, env.REVIEW_EXECUTION_FILE);
  if (stepOutcome === "success" && !executionLog(env.REVIEW_EXECUTION_FILE)) {
    warn("no readable execution log; whether the review could read the PR is unchecked");
  }
  let summary = parsed && !noVerdict ? withOwnerCuts(parsed, repository, prNumber) : parsed;
  const sha = env.REVIEW_COMMIT_SHA ?? "";
  const dislikes = summary && !noVerdict ? readRulings(repository, prNumber) : null;
  if (summary && dislikes) summary = describeApart(summary, dislikes.held, sha);
  // A round with no verdict asks for a re-run, which raises any findings it
  // carries again, so anchoring them now would put each one on the diff twice.
  let { anchored, unanchored } =
    summary && !noVerdict ? prepare(summary, env.REVIEW_MERGE_BASE ?? "") : { anchored: [], unanchored: [] };
  let suppressed: SuppressedFinding[] = [];
  if (summary && dislikes) {
    ({ summary, anchored, suppressed } = applyRulings(summary, anchored, dislikes.ruled, prNumber));
  }

  const runUrl = `https://github.com/${repository}/actions/runs/${runId}`;
  // A quick or area-restricted pass is no merge signal: it keeps the last full
  // verdict in the comment and writes no verdict in the status.
  const partial = env.REVIEW_PARTIAL === "true";

  const importants = anchored.length + unanchored.length + (noVerdict ? 0 : openPriors(summary).length);
  const tally: Tally | null =
    summary && !noVerdict
      ? {
          score: judgedScore(summary.confidence_score),
          impact: summary.impact ?? null,
          important: importants,
          minor: summary.findings.filter((finding) => finding.tag !== "important").length,
          refuted: summary.refuted_findings.length,
        }
      : null;
  // Set once a summary comment shows the score: a partial pass or a fallback review shows none.
  let scored: Tally | null = null;

  let posted = 0;
  let reviewPosted = false;
  try {
    let accepted = anchored.length;
    let rejected: Finding[] = [];
    if (anchored.length > 0) {
      try {
        postReview(repository, prNumber, sha, INLINE_REVIEW_BODY, anchored);
      } catch {
        // The reviews endpoint is all-or-nothing on positions, so one anchor GitHub
        // disagrees with (a force-push that drops the reviewed commit) would cost
        // every comment. Individually, only the bad one is lost, and it lands in the body.
        warn("batch review post failed; falling back to individual comments");
        ({ accepted, rejected } = postEach(repository, prNumber, sha, anchored));
      }
      posted = accepted;
    }
    const lines = [
      ...bodyLines(
        summary,
        noVerdict,
        [...unanchored, ...rejected],
        accepted,
        positiveInt(env.REVIEW_MAX_MINORS, DEFAULT_MAX_MINORS),
      ),
      ...suppressedSection(suppressed),
      ...(dislikes?.truncated
        ? [
            "",
            `👎 rulings were read from the newest ${MAX_COMMENTS} review comments of the repository and this PR's own; older ones suppress nothing.`,
          ]
        : []),
    ];
    const notFull = partial ? "partial" : noVerdict ? "no verdict" : null;
    const counted = dislikes
      ? [...anchored.map(({ finding }) => finding), ...unanchored, ...openPriors(summary)].map(({ file, description }) =>
          findingId(file, description),
        )
      : [];
    const at = new Date();
    try {
      writeSummary(repository, prNumber, {
        heading: REVIEW_HEADING,
        lines,
        runUrl,
        sha,
        at,
        notFull,
        tally,
        counted: counted.length > 0 ? countedLine(sha, counted, at) : undefined,
      });
      scored = partial ? null : tally;
    } catch {
      warn("could not write the summary comment; posting the verdict as a review");
      const body = [REVIEW_HEADING, "", ...lines, "", `<sub>[review run](${runUrl})</sub>`].join("\n");
      postReview(repository, prNumber, sha, body, []);
    }
    reviewPosted = true;
    process.stdout.write(`posted the review of #${prNumber} with ${posted} inline comment(s)\n`);
  } finally {
    const failure = noVerdict ?? (reviewPosted ? null : "the review could not be posted");
    // The status speaks for the head's full review alone. A partial success
    // would turn a failed full review green, a partial failure a passed one red.
    if (sha) {
      const outcome = outcomeDescription(importants);
      if (partial) markUnreviewed(repository, prNumber, sha);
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
      findings: dislikes ? summary?.findings : undefined,
      suppressed_findings: suppressed.length > 0 ? suppressed : undefined,
      confidence_score: scored?.score != null ? heldScore(scored.score, importants) : undefined,
      impact: scored?.score != null ? (scored.impact ?? undefined) : undefined,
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
