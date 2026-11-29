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
