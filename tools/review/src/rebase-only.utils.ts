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
    const oldMergeBase = execFileSync("git", ["merge-base", before, `origin/${baseRef}`], {
      encoding: "utf8",
      cwd,
    }).trim();
    const oldId = patchId(cwd, oldMergeBase, before);
    return oldId !== "" && oldId === patchId(cwd, mergeBase, head);
  } catch {
    return false;
  }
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
      for (const parent of line.split(" ").slice(2)) git("merge-base", "--is-ancestor", parent, `origin/${baseRef}`);
    }
    const tree = git("merge-tree", "--write-tree", prior, mergeBase).split("\n")[0];
    // Never pushed, so never signed: a signing config must not stall the run.
    return git(
      "-c", "user.name=claude-review", "-c", "user.email=claude-review@localhost",
      "commit-tree", "--no-gpg-sign", tree, "-p", prior, "-p", mergeBase, "-m", "prior head replayed on the trunk",
    );
  } catch {
    return null;
  }
}

/**
 * The verdict a head's `claude-review` status carries, from the combined status
 * of `GET commits/<sha>/status`, or null unless that status is `success` with a
 * description: anything else is no verdict to copy.
 */
export function successVerdict(combinedStatus: unknown): string | null {
  const statuses = (combinedStatus as { statuses?: unknown } | null)?.statuses;
  if (!Array.isArray(statuses)) return null;
  const review = statuses.find((status) => status?.context === "claude-review");
  return review?.state === "success" && typeof review.description === "string" ? review.description : null;
}
