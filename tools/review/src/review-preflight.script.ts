import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { movedBaseDescription } from "./base-moved.utils";
import { keepVerdict, minorOnlyPush, minorRanges, reviewedHead } from "./kept-verdict.utils";
import { holdReadyPushes, smallPrLines } from "./opt-ins.utils";
import {
  decideMode,
  diffType,
  generatedPathsRegex,
  isPartialReview,
  newestCleanRecord,
  type PriorRecord,
  parseReviewRequest,
  porcelainPaths,
  positiveInt,
  pushDecision,
  recordedBase,
  reviewableChanges,
  skippedLine,
  workflowPath,
} from "./preflight.utils";
import { METRICS_REF, storedRecords } from "./prior-records.utils";
import {
  type HeadReview,
  headStatus,
  isRebaseOnly,
  namesAnotherPr,
  postedFor,
  replayOnTrunk,
  verdictLink,
} from "./rebase-only.utils";

/**
 * Deterministic review preflight. Asserts the working
 * tree is the PR's current head and clean, resolves the merge base, and decides
 * full versus incremental against the prior record on `ci/review-metrics`,
 * before the model starts. A failure here is a red step the poster's `always()`
 * guarantee turns into a "not reviewed" verdict; the model never re-derives any
 * of it. The action's config restore has not happened yet at this point, so the
 * tree must be exactly the PR head with nothing dirty at all.
 */

function fail(message: string): never {
  process.stdout.write(`::error::${message}\n`);
  process.exit(1);
}

function warn(message: string): void {
  process.stdout.write(`::warning::${message}\n`);
}

function out(name: string, value: string): void {
  appendFileSync(process.env.GITHUB_OUTPUT ?? "preflight-output.txt", `${name}=${value}\n`);
}

// The workflow runs this from the tooling copy, never the PR checkout, so git
// and gh are pointed back at the checkout; unset (tests, a local run), they
// inherit the working directory.
function git(...args: string[]): string {
  return execFileSync("git", args, { encoding: "utf8", cwd: process.env.GITHUB_WORKSPACE }).trim();
}

function gitOk(...args: string[]): boolean {
  try {
    git(...args);
    return true;
  } catch {
    return false;
  }
}

// The checkout persists no credential (see the workflow's checkout step), so a
// network git call borrows gh's for that one command.
const GH_CREDENTIAL = ["-c", "credential.helper=", "-c", "credential.helper=!gh auth git-credential"];

function gh(...args: string[]): string {
  return execFileSync("gh", args, { encoding: "utf8", cwd: process.env.GITHUB_WORKSPACE }).trim();
}

function blob(revisionPath: string): string | null {
  try {
    return git("rev-parse", "--verify", "--quiet", revisionPath);
  } catch {
    return null;
  }
}

function headRefOid(prNumber: string): string {
  return (JSON.parse(gh("pr", "view", prNumber, "--json", "headRefOid")) as { headRefOid: string }).headRefOid;
}

// The combined status lists each context once, at its latest state.
function headReview(sha: string): HeadReview | null {
  const status = gh("api", `repos/${process.env.GITHUB_REPOSITORY}/commits/${sha}/status?per_page=100`);
  return headStatus(JSON.parse(status || "null"));
}

/** The head's state if it was posted for this PR: a commit two PRs share carries one status. */
function ownHeadState(prNumber: string, sha: string): string | null {
  const review = headReview(sha);
  return review && postedFor(review.link, prNumber) ? review.state : null;
}

/** A `claude-review` status that leaves the head unreviewed, and says why. */
function postPending(prNumber: string, sha: string, description: string): void {
  gh(
    "api",
    "--method",
    "POST",
    `repos/${process.env.GITHUB_REPOSITORY}/statuses/${sha}`,
    "-f",
    "state=pending",
    "-f",
    "context=claude-review",
    "-f",
    `description=${description}`,
    "-f",
    `target_url=${verdictLink(process.env.GITHUB_REPOSITORY ?? "", process.env.GITHUB_RUN_ID ?? "", prNumber)}`,
  );
}

/**
 * Leaves a PR under `REVIEW_SMALL_PR_LINES` unreviewed, with a pending status
 * that only `ready-check` accepts, and only with the key set. A head that holds
 * a verdict posted for this PR keeps it, and any doubt reviews.
 */
function skipSmallPr(prNumber: string, headSha: string, mergeBase: string): boolean {
  const defaultBranch = process.env.REVIEW_DEFAULT_BRANCH;
  if (!defaultBranch) return false;
  try {
    const diff = (format: string) => git("diff", format, "--no-ext-diff", "-z", "-M", mergeBase, "HEAD");
    const lines = smallPrLines({
      profile: git("show", `refs/remotes/origin/${defaultBranch}:.claude/project.env`),
      rawZ: diff("--raw"),
      numstatZ: diff("--numstat"),
    });
    if (lines === null) return false;
    const state = ownHeadState(prNumber, headSha);
    if (state === "success" || state === "failure") return false;
    postPending(prNumber, headSha, `Not reviewed (small): ${lines} changed lines`);
    process.stdout.write(`::notice::${lines} changed lines, under REVIEW_SMALL_PR_LINES; no model review of ${headSha}\n`);
    return true;
  } catch {
    warn("could not size the PR against REVIEW_SMALL_PR_LINES; reviewing it");
    return false;
  }
}

/**
 * On a head this PR already reviewed, another PR's verdict may have replaced
 * its own: mark the head pending, so that verdict does not stand for this PR.
 */
function dropForeignVerdict(prNumber: string, sha: string): void {
  try {
    const review = headReview(sha);
    if (review === null || review.state === "pending" || !namesAnotherPr(review.link, prNumber)) return;
    postPending(prNumber, sha, "Not reviewed: the head's status was another PR's verdict; comment @claude review");
  } catch {
    warn("could not replace another PR's claude-review verdict on the head");
  }
}

/**
 * True when the PR's newest round, or the round behind the head's verdict, was
 * reviewed against another base than `baseRef`. That verdict of this PR then
 * turns `pending`: the retarget's own workflow may not have run.
 */
function dropOldBaseVerdict(prNumber: string, sha: string, records: PriorRecord[], baseRef: string): boolean {
  const newest = newestCleanRecord(records);
  if (newest === null) return false;
  let verdict: HeadReview | null = null;
  try {
    const review = headReview(sha);
    if (review && review.state !== "pending" && postedFor(review.link, prNumber)) verdict = review;
  } catch {
    warn("could not read the head's claude-review status");
  }
  const behind = verdict ? recordedBase(records, reviewedHead(sha, verdict.description)) : undefined;
  const moved = newest.base_ref !== baseRef || (behind !== undefined && behind !== baseRef);
  if (moved && verdict) {
    postPending(prNumber, sha, `Not reviewed on base ${baseRef.slice(0, 40)}; comment @claude review full`);
  }
  return moved;
}

/** `REVIEW_HOLD_READY_PUSHES` on the default branch; any doubt reviews. */
function holdSet(): boolean {
  const defaultBranch = process.env.REVIEW_DEFAULT_BRANCH;
  const profile = `refs/remotes/origin/${defaultBranch}:.claude/project.env`;
  if (!defaultBranch || !gitOk("cat-file", "-e", profile)) return false;
  const hold = holdReadyPushes(git("show", profile));
  if (hold === null) warn("cannot read the value of REVIEW_HOLD_READY_PUSHES; reviewing the push");
  return hold === true;
}

function priorRecords(prNumber: string): PriorRecord[] {
  return storedRecords(prNumber, git, warn).map(({ path, record }) => ({
    path,
    commit_sha: typeof record.commit_sha === "string" ? record.commit_sha : null,
    base_ref: typeof record.base_ref === "string" ? record.base_ref : null,
    timestamp: typeof record.timestamp === "string" ? record.timestamp : "",
    is_error: record.is_error === true,
    partial: isPartialReview(record.review_depth, record.review_areas),
    minors: minorRanges(record),
  }));
}

/**
 * A push that only rebases the PR keeps the previous head's verdict: when the
 * old head's `success` status stands for the same patch, copy it to the new head
 * and skip the paid round. The description names the old head and ends with its
 * count text (`keptDescription`): the state labels and ready-check parse the
 * importants count after the last `; `, and the run link marks the copy. Every
 * other case, including any failure along the way, returns false and reviews as
 * usual.
 */
function carryOverVerdict(headSha: string, baseRef: string, mergeBase: string, records: PriorRecord[]): boolean {
  return carry(headSha, baseRef, records, (before) =>
    isRebaseOnly({ cwd: process.env.GITHUB_WORKSPACE, baseRef, before, head: headSha, mergeBase }),
  );
}

/**
 * A push that changes only the lines of the old head's own round's nits keeps
 * that round's verdict when the round listed no important. Only a head with its
 * own record is a base, so a kept head never chains into another kept one; a
 * merge in the range, a force-push or any doubt reviews as usual.
 */
function carryMinorOnlyVerdict(headSha: string, baseRef: string, records: PriorRecord[]): boolean {
  return carry(headSha, baseRef, records, (before) => minorOnlyPush({ before, head: headSha, records, git, gitOk }));
}

/** Copies a verdict only when the round that reviewed it was on the PR's base, and checks the base after the write. */
function carry(headSha: string, baseRef: string, records: PriorRecord[], samePush: (before: string) => boolean): boolean {
  const pr = process.env.REVIEW_PR_NUMBER ?? "";
  return keepVerdict({
    head: headSha,
    before: process.env.REVIEW_BEFORE_SHA ?? "",
    after: process.env.REVIEW_AFTER_SHA,
    repository: process.env.GITHUB_REPOSITORY ?? "",
    runId: process.env.GITHUB_RUN_ID ?? "",
    gh,
    headReview,
    fetchBefore: (before) => gitOk(...GH_CREDENTIAL, "fetch", "origin", before),
    pr,
    samePush,
    reviewedOnBase: (sha) => recordedBase(records, sha) === baseRef,
    movedBase: () => movedBaseDescription(baseRef, () => gh("pr", "view", pr, "--json", "baseRefName")),
  });
}

function main(): void {
  const prNumber = process.env.REVIEW_PR_NUMBER ?? "";
  if (!/^\d+$/.test(prNumber)) fail("REVIEW_PR_NUMBER missing or not a number");
  const trigger = process.env.REVIEW_TRIGGER ?? "";
  const request = parseReviewRequest(process.env.REVIEW_COMMENT ?? "");
  out("depth", request.depth);
  out("areas", request.areas.join(", ") || "gated");
  out("partial", String(isPartialReview(request.depth, request.areas)));

  let headSha = headRefOid(prNumber);
  if (git("rev-parse", "HEAD") !== headSha) {
    // A push can land between the checkout step and here; re-sync once, then
    // re-read the head so a push during the re-sync fails rather than lies.
    warn("working tree is behind the PR head; re-syncing");
    gitOk("-c", "advice.detachedHead=false", "checkout", headSha) || gh("pr", "checkout", prNumber);
    headSha = headRefOid(prNumber);
    if (git("rev-parse", "HEAD") !== headSha) {
      fail(`working tree is not the PR head (${headSha}); a push is racing this run`);
    }
  }
  out("sha", headSha);

  // claude-code-action refuses a run whose workflow file differs from the default
  // branch's copy, so no review can come of this one: say so on the head before
  // the setup and the poster spend a minute reaching a "re-run" that cannot pass.
  const workflow = workflowPath(process.env.GITHUB_WORKFLOW_REF ?? "", process.env.GITHUB_REPOSITORY ?? "");
  const defaultBranch = process.env.REVIEW_DEFAULT_BRANCH ?? "";
  if (
    workflow &&
    defaultBranch &&
    blob(`${process.env.GITHUB_SHA}:${workflow}`) !== blob(`refs/remotes/origin/${defaultBranch}:${workflow}`)
  ) {
    postPending(prNumber, headSha, "Not reviewed: this PR changes the review workflow, so it needs a human review");
    process.stdout.write(`::notice::${workflow} differs from ${defaultBranch}'s copy; the review cannot run on this PR\n`);
    out("skip", "true");
    return;
  }

  const dirty = porcelainPaths(git("status", "--porcelain"));
  if (dirty.length > 0) {
    fail(`working tree is dirty before the review started: ${dirty.join(", ")}`);
  }

  const baseRef = (JSON.parse(gh("pr", "view", prNumber, "--json", "baseRefName")) as { baseRefName: string })
    .baseRefName;
  const mergeBase = git("merge-base", `refs/remotes/origin/${baseRef}`, "HEAD");
  out("merge_base", mergeBase);
  out("base_ref", baseRef);

  // The checkout's refs date from the start of the run; refresh so a record the
  // previous run persisted minutes ago is visible. Absence tolerated: no ref
  // means no prior record, which resolves to a full review, never a halt.
  const fetched = gitOk(...GH_CREDENTIAL, "fetch", "origin", "ci/review-metrics");
  if (!fetched) warn("could not fetch ci/review-metrics; resolving mode as full");
  const records = priorRecords(prNumber);

  const baseChanged = dropOldBaseVerdict(prNumber, headSha, records, baseRef);

  // A head with a record of this PR is not carried over: its own round may sit
  // there, hidden under another PR's status.
  const recorded = records.some((record) => record.commit_sha === headSha);
  if (trigger === "synchronize" && !recorded && carryOverVerdict(headSha, baseRef, mergeBase, records)) {
    process.stdout.write(`::notice::${headSha} is the previous head's patch rebased; its claude-review verdict was copied\n`);
    out("skip", "true");
    return;
  }

  if (trigger === "synchronize" && carryMinorOnlyVerdict(headSha, baseRef, records)) {
    process.stdout.write(`::notice::${headSha} changes only the lines of the previous head's minors; its claude-review verdict was kept\n`);
    out("skip", "true");
    return;
  }

  // Only on a PR with no round, whose importants a skip would drop, and never
  // on a request; an unfetched ref cannot say there was none.
  if (trigger !== "comment" && fetched && records.length === 0 && skipSmallPr(prNumber, headSha, mergeBase)) {
    out("skip", "true");
    return;
  }

  const prior = newestCleanRecord(records);
  const priorSha = prior?.commit_sha ?? null;
  let hasMerges = false;
  if (priorSha !== null) {
    try {
      hasMerges = git("rev-list", `${priorSha}..HEAD`, "--merges").length > 0;
    } catch {
      hasMerges = true; // unknown prior object; resolves to full below
    }
  }
  const decision = decideMode({
    prior,
    headSha,
    trigger,
    forceFull: request.full,
    baseChanged,
    isAncestor: priorSha !== null && gitOk("merge-base", "--is-ancestor", priorSha, "HEAD"),
    hasMerges,
    trunkReplay:
      hasMerges && priorSha !== null
        ? replayOnTrunk({ cwd: process.env.GITHUB_WORKSPACE, baseRef, prior: priorSha, mergeBase })
        : null,
  });

  if (decision.kind === "skip-duplicate") {
    process.stdout.write(`::notice::head ${headSha} already reviewed (${decision.priorPath}); nothing new to review\n`);
    dropForeignVerdict(prNumber, headSha);
    out("skip", "true");
    return;
  }
  // After the duplicate skip, so a ready_for_review on a head already reviewed
  // keeps its verdict instead of turning pending. A comment is a person asking
  // on purpose, so only a push is held, by the budget or by the opt-in;
  // `pending` keeps the required check from passing an unreviewed head.
  const budget = positiveInt(process.env.REVIEW_MAX_ROUNDS, 5);
  const hold = trigger === "synchronize" && holdSet();
  const spend =
    trigger === "comment"
      ? "review"
      : pushDecision(records, budget, baseChanged ? null : ownHeadState(prNumber, headSha), hold);
  if (spend === "keep") {
    process.stdout.write(`::notice::head ${headSha} already carries a review verdict; keeping it\n`);
    out("skip", "true");
    return;
  }
  if (spend === "held") {
    postPending(prNumber, headSha, "Not reviewed: held after a push; comment @claude review to run it");
    process.stdout.write(`::notice::REVIEW_HOLD_READY_PUSHES holds ${headSha}; no model review until @claude review\n`);
    out("skip", "true");
    return;
  }
  if (spend === "hold") {
    const rounds = `${budget} review ${budget === 1 ? "round" : "rounds"}`;
    postPending(prNumber, headSha, `Not reviewed: this PR used its ${rounds}; comment @claude review to run another`);
    process.stdout.write(`::notice::${rounds} spent on this PR; skipping the paid review of ${headSha}\n`);
    out("skip", "true");
    return;
  }
  // The regex comes from the base branch's profile: the PR's own copy could set
  // it to match everything and hide the whole change from the reviewers.
  try {
    const profile = gitOk("cat-file", "-e", `refs/remotes/origin/${baseRef}:.claude/project.env`)
      ? git("show", `refs/remotes/origin/${baseRef}:.claude/project.env`)
      : "";
    const numstat = git("-c", "core.quotePath=false", "diff", "--numstat", "-z", "-M",
      decision.kind === "incremental" ? decision.fromSha : mergeBase, "HEAD");
    const delta = reviewableChanges(numstat, generatedPathsRegex(profile));
    out("changed_line", `Changed lines: ${delta.lines} across ${delta.files} reviewable files`);
    // Over every path, the skipped ones too: a lockfile beside docs is not docs-only.
    out("diff_type", diffType(numstat));
    if (delta.skipped.length > 0) out("skipped_line", skippedLine(delta.skipped));
  } catch {
    warn("could not size the reviewable change; the review falls back to the whole diff");
  }
  if (decision.kind === "incremental" && hasMerges && priorSha !== null) {
    // The replay exists only in this checkout: the model job rebuilds it.
    out("replay_prior", priorSha);
    out("replay_sha", decision.fromSha);
  }
  const priorNote = decision.priorPath ? ` (prior record: ${decision.priorPath} on ${METRICS_REF})` : "";
  out(
    "mode_line",
    decision.kind === "incremental" ? `Mode: incremental from ${decision.fromSha}${priorNote}` : `Mode: full${priorNote}`,
  );
}

// ESM-native `require.main === module`; keeps unit-test imports side-effect free.
if (import.meta.url === `file://${process.argv[1]}`) {
  main();
}
