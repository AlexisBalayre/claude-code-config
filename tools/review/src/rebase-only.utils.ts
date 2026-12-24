import { execFileSync } from "node:child_process";

function patchId(cwd: string | undefined, mergeBase: string, head: string): string {
  const options = { encoding: "utf8", cwd, maxBuffer: 256 * 1024 * 1024 } as const;
  const diff = execFileSync("git", ["diff", `${mergeBase}..${head}`], options);
  // --verbatim, not the default: the default strips whitespace, so a push that
  // only re-indents (a change in Python or YAML) would share its predecessor's id.
  return execFileSync("git", ["patch-id", "--verbatim"], { ...options, input: diff }).split(" ")[0];
}

/**
 * True only when `head` carries the same patch against `mergeBase` that
 * `before` carried against its own merge base with `baseRef`. Any git failure,
 * an object that is not local, or an empty diff answers false: a free pass is
 * never the fallback.
 */
export function isRebaseOnly(args: {
  cwd?: string;
  baseRef: string;
  before: string;
  head: string;
  mergeBase: string;
}): boolean {
  const { cwd, baseRef, before, head, mergeBase } = args;
  try {
    const oldMergeBase = execFileSync("git", ["merge-base", before, `refs/remotes/origin/${baseRef}`], {
      encoding: "utf8",
      cwd,
    }).trim();
    const oldId = patchId(cwd, oldMergeBase, before);
    return oldId !== "" && oldId === patchId(cwd, mergeBase, head);
  } catch {
    return false;
  }
}

// Fixed identity and date, so the same inputs give the same SHA on any runner.
// Through the environment, which outranks every git config.
const REPLAY_IDENTITY = {
  GIT_AUTHOR_NAME: "claude-review",
  GIT_AUTHOR_EMAIL: "claude-review@localhost",
  GIT_AUTHOR_DATE: "@0 +0000",
  GIT_COMMITTER_NAME: "claude-review",
  GIT_COMMITTER_EMAIL: "claude-review@localhost",
  GIT_COMMITTER_DATE: "@0 +0000",
};

/**
 * The commit holding `prior`'s patch replayed onto `mergeBase`. It is never
 * pushed, so the gate and the model job each build it. Throws when the replay
 * conflicts or git fails.
 */
export function replayCommit(args: { cwd?: string; prior: string; mergeBase: string }): string {
  const { cwd, prior, mergeBase } = args;
  const options = { encoding: "utf8", cwd, env: { ...process.env, ...REPLAY_IDENTITY } } as const;
  const git = (...gitArgs: string[]) => execFileSync("git", gitArgs, options).trim();
  const tree = git("merge-tree", "--write-tree", prior, mergeBase).split("\n")[0];
  // Never signed: a signature would change the SHA, and a signing config must not stall the run.
  return git("commit-tree", "--no-gpg-sign", tree, "-p", prior, "-p", mergeBase, "-m", "prior head replayed on the trunk");
}

/**
 * A commit holding `prior`'s patch replayed onto `mergeBase`, when every merge
 * in `prior..HEAD` brings in only `origin/<baseRef>`: the diff from it to
 * `HEAD` is the PR's own change since `prior`, without what the trunk brought.
 * Null when a merge brings in anything else, the replay conflicts, or git fails.
 */
export function replayOnTrunk(args: {
  cwd?: string;
  baseRef: string;
  prior: string;
  mergeBase: string;
}): string | null {
  const { cwd, baseRef, prior, mergeBase } = args;
  const git = (...gitArgs: string[]) => execFileSync("git", gitArgs, { encoding: "utf8", cwd }).trim();
  try {
    // The trunk's own merge commits are in the range too; their other parents
    // are on the trunk, so they pass like the PR's merge of it.
    for (const line of git("rev-list", "--merges", "--parents", `${prior}..HEAD`).split("\n").filter(Boolean)) {
      for (const parent of line.split(" ").slice(2)) git("merge-base", "--is-ancestor", parent, `refs/remotes/origin/${baseRef}`);
    }
    return replayCommit({ cwd, prior, mergeBase });
  } catch {
    return null;
  }
}

/**
 * A verdict status's link to its run. It also names the PR: a status belongs to
 * the commit, which two PRs can share.
 */
export function verdictLink(repository: string, runId: string, pr: string | number): string {
  return `https://github.com/${repository}/actions/runs/${runId}?pr=${pr}`;
}

/** A head's `claude-review` status; `link` is its `target_url`, empty when it has none. */
export interface HeadReview {
  state: string;
  description: string;
  link: string;
}

/** The `claude-review` status of `GET commits/<sha>/status`, or null when the head has none. */
export function headStatus(combinedStatus: unknown): HeadReview | null {
  const statuses = (combinedStatus as { statuses?: unknown } | null)?.statuses;
  if (!Array.isArray(statuses)) return null;
  const review = statuses.find((status) => status?.context === "claude-review");
  if (typeof review?.state !== "string") return null;
  return { state: review.state, description: review.description ?? "", link: review.target_url ?? "" };
}

function postedFor(link: string, pr: string): boolean {
  return link.endsWith(`?pr=${pr}`);
}

/**
 * True only for a link that names another PR than `pr`. One that names none is
 * not known to be another's: this guards what may be overwritten, while what
 * grants a verdict asks for the PR's own link.
 */
export function namesAnotherPr(link: string, pr: string): boolean {
  return /[?]pr=\d+$/.test(link) && !postedFor(link, pr);
}

export function ownReviewState(combinedStatus: unknown, pr: string): string | null {
  const review = headStatus(combinedStatus);
  return review && postedFor(review.link, pr) ? review.state : null;
}

/**
 * The verdict a head's `claude-review` status carries, or null unless that status
 * is `success` with a description and was posted for `pr`: anything else is no
 * verdict to copy.
 */
export function successVerdict(combinedStatus: unknown, pr: string): string | null {
  const review = headStatus(combinedStatus);
  return review?.state === "success" && postedFor(review.link, pr) && review.description ? review.description : null;
}
