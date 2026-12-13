export const METRICS_REF = "origin/ci/review-metrics";

export interface StoredRecord {
  /** Branch-relative path, e.g. `records/123.json`. */
  path: string;
  record: Record<string, unknown>;
}

/** Every readable record of the PR on `ci/review-metrics`, as stored. */
export function storedRecords(
  prNumber: string,
  git: (...args: string[]) => string,
  warn: (message: string) => void,
): StoredRecord[] {
  let hits: string;
  try {
    // `:(top)` anchors the pathspec at the repo root: run from the package
    // directory (tests, a local run), a plain `records/` would match nothing.
    hits = git("grep", "-l", `"pr_number": ${prNumber},`, `refs/remotes/${METRICS_REF}`, "--", ":(top)records/");
  } catch {
    // git grep exits non-zero on no match and when the ref is absent; either
    // way there is no record to read.
    return [];
  }
  const records: StoredRecord[] = [];
  for (const hit of hits.split("\n").filter(Boolean)) {
    try {
      const record: unknown = JSON.parse(git("show", hit));
      if (typeof record !== "object" || record === null) throw new Error("not an object");
      records.push({ path: hit.slice(hit.indexOf(":") + 1), record: record as Record<string, unknown> });
    } catch {
      warn(`unreadable record ${hit}; skipping it`);
    }
  }
  return records;
}
