import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import {
  budgetDecision,
  decideMode,
  generatedPathsRegex,
  isPartialReview,
  newestCleanRecord,
  ownMinors,
  type PriorRecord,
  parseReviewRequest,
  porcelainPaths,
  positiveInt,
  reviewableChanges,
  skippedLine,
  workflowPath,
} from "./preflight.utils";
import { keptDescription, minorRanges, onlyMinorLines } from "./kept-verdict.utils";
import { isRebaseOnly, replayOnTrunk, successVerdict } from "./rebase-only.utils";

/**
 * Deterministic review preflight. Asserts the working
 * tree is the PR's current head and clean, resolves the merge base, and decides
 * full versus incremental against the prior record on `ci/review-metrics`,
 * before the model starts. A failure here is a red step the poster's `always()`
 * guarantee turns into a "not reviewed" verdict; the model never re-derives any
 * of it. The action's config restore has not happened yet at this point, so the
 * tree must be exactly the PR head with nothing dirty at all.
 */

const METRICS_REF = "origin/ci/review-metrics";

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
function headReviewState(sha: string): string | null {
  const state = gh(
    "api",
    `repos/${process.env.GITHUB_REPOSITORY}/commits/${sha}/status`,
    "--jq",
    '.statuses[] | select(.context == "claude-review") | .state',
  );
  return state || null;
}

function priorRecords(prNumber: string): PriorRecord[] {
  let hits: string;
  try {
    // `:(top)` anchors the pathspec at the repo root: run from the package
    // directory (tests, a local run), a plain `records/` would match nothing.
    hits = git("grep", "-l", `"pr_number": ${prNumber},`, METRICS_REF, "--", ":(top)records/");
  } catch {
    // git grep exits non-zero on no match and when the ref is absent; either
    // way there is no prior record to key off.
    return [];
  }
  const records: PriorRecord[] = [];
  for (const hit of hits.split("\n").filter(Boolean)) {
    try {
      const parsed = JSON.parse(git("show", hit)) as Record<string, unknown>;
      records.push({
        path: hit.slice(hit.indexOf(":") + 1),
        commit_sha: typeof parsed.commit_sha === "string" ? parsed.commit_sha : null,
        timestamp: typeof parsed.timestamp === "string" ? parsed.timestamp : "",
        is_error: parsed.is_error === true,
        partial: isPartialReview(parsed.review_depth, parsed.review_areas),
        minors: minorRanges(parsed),
      });
    } catch {
      warn(`unreadable record ${hit}; skipping it`);
    }
  }
  return records;
}

/**
 * A push that only rebases the PR keeps the previous head's verdict: when the
 * old head's `success` status stands for the same patch, copy it to the new head
 * and skip the paid round. The description names the old head and ends with its
 * count text (`keptDescription`): the state labels and ready-check parse the
 * importants count after the last `; `, and the run link marks the copy. Every
 * other case, including any failure along the way, returns false and reviews as usual.
 */
function carryOverVerdict(headSha: string, baseRef: string, mergeBase: string): boolean {
  return keepVerdict(headSha, (before) => isRebaseOnly({ cwd: process.env.GITHUB_WORKSPACE, baseRef, before, head: headSha, mergeBase }));
}

/**
 * A push that changes only the lines of the old head's own round's nits keeps
 * that round's verdict when the round listed no important. Only a head with its
 * own record is a base, so a kept head never chains into another kept one; a
 * merge in the range, a force-push or any doubt reviews as usual.
 */
function carryMinorOnlyVerdict(headSha: string, records: PriorRecord[]): boolean {
  return keepVerdict(headSha, (before) => {
    const minors = ownMinors(records, before);
    if (minors === null) return false;
    if (!gitOk("merge-base", "--is-ancestor", before, headSha) || git("rev-list", `${before}..${headSha}`, "--merges") !== "") {
      return false;
    }
    // --no-renames: a rename shows as a delete and an add, which no nit range covers.
    return onlyMinorLines(git("diff", "-U0", "--no-color", "--no-ext-diff", "--no-renames", before, headSha), minors);
  });
}

function keepVerdict(headSha: string, samePush: (before: string) => boolean): boolean {
  const before = process.env.REVIEW_BEFORE_SHA ?? "";
  const repository = process.env.GITHUB_REPOSITORY ?? "";
  if (!/^[0-9a-f]{40}$/.test(before) || before === headSha || process.env.REVIEW_AFTER_SHA !== headSha) return false;
  try {
    const verdict = successVerdict(JSON.parse(gh("api", `repos/${repository}/commits/${before}/status`)));
    if (verdict === null) return false;
    if (!gitOk(...GH_CREDENTIAL, "fetch", "origin", before)) return false;
    if (!samePush(before)) return false;
    gh(
      "api",
      "--method",
      "POST",
      `repos/${repository}/statuses/${headSha}`,
      "-f",
      "state=success",
      "-f",
      "context=claude-review",
      "-f",
      `description=${keptDescription(before, verdict)}`,
      "-f",
      `target_url=https://github.com/${repository}/actions/runs/${process.env.GITHUB_RUN_ID}`,
    );
    return true;
  } catch {
    return false;
  }
}

async function main(): Promise<void> {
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
    blob(`${process.env.GITHUB_SHA}:${workflow}`) !== blob(`origin/${defaultBranch}:${workflow}`)
  ) {
    gh(
      "api",
      "--method",
      "POST",
      `repos/${process.env.GITHUB_REPOSITORY}/statuses/${headSha}`,
      "-f",
      "state=pending",
      "-f",
      "context=claude-review",
      "-f",
      "description=Not reviewed: this PR changes the review workflow, so it needs a human review",
      "-f",
      `target_url=https://github.com/${process.env.GITHUB_REPOSITORY}/actions/runs/${process.env.GITHUB_RUN_ID}`,
    );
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
  const mergeBase = git("merge-base", `origin/${baseRef}`, "HEAD");
  out("merge_base", mergeBase);

  if (trigger === "synchronize" && carryOverVerdict(headSha, baseRef, mergeBase)) {
    process.stdout.write(`::notice::${headSha} is the previous head's patch rebased; its claude-review verdict was copied\n`);
    out("skip", "true");
    return;
  }

  // The checkout's refs date from the start of the run; refresh so a record the
  // previous run persisted minutes ago is visible. Absence tolerated: no ref
  // means no prior record, which resolves to a full review, never a halt.
  gitOk(...GH_CREDENTIAL, "fetch", "origin", "ci/review-metrics") ||
    warn("could not fetch ci/review-metrics; resolving mode as full");
  let records = priorRecords(prNumber);
  if (records.length === 0 && trigger === "synchronize") {
    // A queued synchronize run can start while the prior run's persist-metrics
    // job is still writing its record; one short retry covers the race.
    await new Promise((resolve) => setTimeout(resolve, 30_000));
    gitOk(...GH_CREDENTIAL, "fetch", "origin", "ci/review-metrics");
    records = priorRecords(prNumber);
  }

  if (trigger === "synchronize" && carryMinorOnlyVerdict(headSha, records)) {
    process.stdout.write(`::notice::${headSha} changes only the lines of the previous head's minors; its claude-review verdict was kept\n`);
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
    isAncestor: priorSha !== null && gitOk("merge-base", "--is-ancestor", priorSha, "HEAD"),
    hasMerges,
    trunkReplay:
      hasMerges && priorSha !== null
        ? replayOnTrunk({ cwd: process.env.GITHUB_WORKSPACE, baseRef, prior: priorSha, mergeBase })
        : null,
  });

  if (decision.kind === "skip-duplicate") {
    process.stdout.write(`::notice::head ${headSha} already reviewed (${decision.priorPath}); nothing new to review\n`);
    out("skip", "true");
    return;
  }
  // After the duplicate skip, so a ready_for_review on a head already reviewed
  // keeps its verdict instead of turning pending. A comment is a person asking
  // on purpose, so only a push is held to the budget; `pending` keeps the
  // required check from passing an unreviewed head.
  const budget = positiveInt(process.env.REVIEW_MAX_ROUNDS, 5);
  const spend = trigger === "comment" ? "review" : budgetDecision(records, budget, headReviewState(headSha));
  if (spend === "keep") {
    process.stdout.write(`::notice::head ${headSha} already carries a review verdict; keeping it\n`);
    out("skip", "true");
    return;
  }
  if (spend === "hold") {
    gh(
      "api",
      "--method",
      "POST",
      `repos/${process.env.GITHUB_REPOSITORY}/statuses/${headSha}`,
      "-f",
      "state=pending",
      "-f",
      "context=claude-review",
      "-f",
      `description=Not reviewed: this PR used its ${budget} review rounds; comment @claude review to run another`,
      "-f",
      `target_url=https://github.com/${process.env.GITHUB_REPOSITORY}/actions/runs/${process.env.GITHUB_RUN_ID}`,
    );
    process.stdout.write(`::notice::${budget} review rounds spent on this PR; skipping the paid review of ${headSha}\n`);
    out("skip", "true");
    return;
  }
  // The regex comes from the base branch's profile: the PR's own copy could set
  // it to match everything and hide the whole change from the reviewers.
  try {
    const profile = gitOk("cat-file", "-e", `origin/${baseRef}:.claude/project.env`)
      ? git("show", `origin/${baseRef}:.claude/project.env`)
      : "";
    const delta = reviewableChanges(
      git("-c", "core.quotePath=false", "diff", "--numstat", "-z", "-M",
        decision.kind === "incremental" ? decision.fromSha : mergeBase, "HEAD"),
      generatedPathsRegex(profile),
    );
    out("changed_line", `Changed lines: ${delta.lines} across ${delta.files} reviewable files`);
    if (delta.skipped.length > 0) out("skipped_line", skippedLine(delta.skipped));
  } catch {
    warn("could not size the reviewable change; the review falls back to the whole diff");
  }
  out(
    "mode_line",
    decision.kind === "incremental"
      ? `Mode: incremental from ${decision.fromSha} (prior record: ${decision.priorPath} on ${METRICS_REF})`
      : "Mode: full",
  );
}

// ESM-native `require.main === module`; keeps unit-test imports side-effect free.
if (import.meta.url === `file://${process.argv[1]}`) {
  await main();
}
