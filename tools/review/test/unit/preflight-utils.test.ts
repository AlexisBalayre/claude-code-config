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
  reviewedHeads,
  skippedLine,
  workflowPath,
} from "@src/preflight.utils";
import { describe, expect, it } from "vitest";

function record(overrides: Partial<PriorRecord> = {}): PriorRecord {
  return {
    path: "records/1.json",
    commit_sha: "aaa",
    timestamp: "2026-08-01T00:00:00.000Z",
    is_error: false,
    partial: false,
    ...overrides,
  };
}

describe("workflowPath", () => {
  it("strips the repository and the ref", () => {
    expect(workflowPath("o/r/.github/workflows/review.yml@refs/pull/7/merge", "o/r")).toBe(
      ".github/workflows/review.yml",
    );
  });

  it("keeps an @ that belongs to the ref out of the path", () => {
    expect(workflowPath("o/r/.github/workflows/review.yml@refs/heads/a@b", "o/r")).toBe(
      ".github/workflows/review.yml",
    );
  });

  it("yields nothing for a workflow of another repository", () => {
    expect(workflowPath("o/other/.github/workflows/review.yml@refs/heads/main", "o/r")).toBeNull();
  });

  it("yields nothing outside a workflow run", () => {
    expect(workflowPath("", "")).toBeNull();
  });
});

describe("porcelainPaths", () => {
  it("extracts the path from a status entry", () => {
    expect(porcelainPaths(" M src/a.ts\n?? src/b.ts")).toEqual(["src/a.ts", "src/b.ts"]);
  });

  it("includes both sides of a rename", () => {
    expect(porcelainPaths("R  old.ts -> new.ts")).toEqual(["old.ts", "new.ts"]);
  });

  it("strips the quoting git applies to special characters", () => {
    expect(porcelainPaths('?? "with space.ts"')).toEqual(["with space.ts"]);
  });

  it("yields nothing for a clean tree", () => {
    expect(porcelainPaths("")).toEqual([]);
  });
});

describe("ownMinors", () => {
  const minors = [{ file: "a.ts", from: 1, to: 2 }];

  it("takes the nit ranges of the old head's own newest complete record", () => {
    const older = record({ commit_sha: "b", timestamp: "2026-08-01T00:00:00.000Z", minors: [] });
    const newer = record({ commit_sha: "b", timestamp: "2026-08-02T00:00:00.000Z", minors });
    expect(ownMinors([older, newer], "b")).toEqual(minors);
  });

  it("is null for a kept head, which has no record of its own", () => {
    expect(ownMinors([record({ commit_sha: "a", minors })], "b")).toBeNull();
  });

  it("is null when the old head's record is partial or errored", () => {
    expect(ownMinors([record({ commit_sha: "b", minors, partial: true })], "b")).toBeNull();
    expect(ownMinors([record({ commit_sha: "b", minors, is_error: true })], "b")).toBeNull();
  });

  it("is null when the round listed an important", () => {
    expect(ownMinors([record({ commit_sha: "b", minors: null })], "b")).toBeNull();
    expect(ownMinors([record({ commit_sha: "b" })], "b")).toBeNull();
  });
});

describe("newestCleanRecord", () => {
  it("picks the newest by timestamp", () => {
    const older = record({ path: "records/1.json", timestamp: "2026-08-01T00:00:00.000Z" });
    const newer = record({ path: "records/2.json", timestamp: "2026-08-02T00:00:00.000Z" });
    expect(newestCleanRecord([older, newer])).toBe(newer);
    expect(newestCleanRecord([newer, older])).toBe(newer);
  });

  it("ignores errored records and records without a sha", () => {
    const errored = record({ timestamp: "2026-08-03T00:00:00.000Z", is_error: true });
    const shaless = record({ timestamp: "2026-08-03T00:00:00.000Z", commit_sha: null });
    const clean = record();
    expect(newestCleanRecord([errored, shaless, clean])).toBe(clean);
  });

  it("never takes a partial review as the prior", () => {
    const partial = record({ timestamp: "2026-08-03T00:00:00.000Z", partial: true });
    const complete = record();
    expect(newestCleanRecord([partial, complete])).toBe(complete);
  });

  it("returns null when nothing usable exists", () => {
    expect(newestCleanRecord([record({ is_error: true })])).toBeNull();
    expect(newestCleanRecord([])).toBeNull();
  });
});

describe("decideMode", () => {
  const base = {
    headSha: "bbb",
    trigger: "synchronize",
    forceFull: false,
    isAncestor: true,
    hasMerges: false,
    trunkReplay: null,
    rounds: 1,
  };

  it("resolves full when the PR has never been reviewed", () => {
    expect(decideMode({ ...base, prior: null })).toEqual({ kind: "full" });
  });

  it("skips a synchronize retrigger of an already-reviewed head", () => {
    expect(decideMode({ ...base, prior: record({ commit_sha: "bbb" }) })).toEqual({
      kind: "skip-duplicate",
      priorPath: "records/1.json",
    });
  });

  it("re-reviews an already-reviewed head when a human asked by comment", () => {
    expect(decideMode({ ...base, prior: record({ commit_sha: "bbb" }), trigger: "comment" })).toEqual({
      kind: "full",
      priorPath: "records/1.json",
    });
  });

  it("resolves incremental from the prior head on a clean fast-forward", () => {
    expect(decideMode({ ...base, prior: record() })).toEqual({
      kind: "incremental",
      fromSha: "aaa",
      priorPath: "records/1.json",
    });
  });

  it("honors an explicit full request over an eligible delta", () => {
    expect(decideMode({ ...base, prior: record(), forceFull: true, rounds: 3 })).toEqual({
      kind: "full",
      priorPath: "records/1.json",
    });
  });

  it("falls back to full when a rebase broke ancestry", () => {
    expect(decideMode({ ...base, prior: record(), isAncestor: false, rounds: 3 })).toEqual({
      kind: "full",
      priorPath: "records/1.json",
    });
  });

  it("falls back to full when a merge in the delta brings in more than the base", () => {
    expect(decideMode({ ...base, prior: record(), hasMerges: true, rounds: 3 })).toEqual({
      kind: "full",
      priorPath: "records/1.json",
    });
  });

  it("reviews from the prior head replayed on the base when the delta's merges only bring the base in", () => {
    expect(decideMode({ ...base, prior: record(), hasMerges: true, trunkReplay: "ccc" })).toEqual({
      kind: "incremental",
      fromSha: "ccc",
      priorPath: "records/1.json",
    });
  });
});

describe("the full round every third head", () => {
  const base = {
    prior: record(),
    headSha: "bbb",
    trigger: "synchronize",
    forceFull: false,
    isAncestor: true,
    hasMerges: false,
    trunkReplay: null,
  };

  it.each([
    [1, "incremental"],
    [2, "incremental"],
    [3, "full"],
    [4, "incremental"],
    [6, "full"],
  ])("after %i reviewed heads a push is %s", (rounds, kind) => {
    expect(decideMode({ ...base, rounds }).kind).toBe(kind);
  });

  it("hands the poster the prior head, not its replay", () => {
    expect(decideMode({ ...base, rounds: 3, hasMerges: true, trunkReplay: "ccc" })).toEqual({
      kind: "full",
      priorPath: "records/1.json",
      deltaBase: "aaa",
    });
  });

  it("takes its turn on a plain comment's review of a new head too", () => {
    expect(decideMode({ ...base, rounds: 3, trigger: "comment" }).kind).toBe("full");
  });

  it("counts each complete, non-errored head once", () => {
    const records = [
      record(),
      record(),
      record({ commit_sha: "bbb" }),
      record({ commit_sha: "ccc", is_error: true }),
      record({ commit_sha: "ddd", partial: true }),
      record({ commit_sha: null }),
    ];
    expect(reviewedHeads(records)).toBe(2);
  });
});

describe("isPartialReview", () => {
  it("counts a quick review as partial", () => {
    expect(isPartialReview("quick", [])).toBe(true);
  });

  it("counts a review restricted to named areas as partial", () => {
    expect(isPartialReview("deep", ["security"])).toBe(true);
  });

  it("counts a standard or deep review of the gated areas as complete", () => {
    expect(isPartialReview("standard", [])).toBe(false);
    expect(isPartialReview("deep", [])).toBe(false);
  });

  it("reads a record from before the request fields as complete", () => {
    expect(isPartialReview(undefined, undefined)).toBe(false);
  });
});

describe("parseReviewRequest", () => {
  const standard = { full: false, depth: "standard", areas: [] };

  it.each([
    ["asks for a standard review of the gated areas by default", "@claude review", standard],
    [
      "reads full, a depth, and areas in any order",
      "@claude review security deep full quality",
      { full: true, depth: "deep", areas: ["security", "quality"] },
    ],
    ["ignores case", "@Claude Review Quick Correctness", { ...standard, depth: "quick", areas: ["correctness"] }],
    [
      "splits words on commas",
      "@claude review correctness,security",
      { ...standard, areas: ["correctness", "security"] },
    ],
    ["reads a keyword before a full stop", "@claude review full.", { ...standard, full: true }],
    ["reads a keyword in a code span", "`@claude review full`", { ...standard, full: true }],
    ["reads a keyword in bold", "**@claude review deep**", { ...standard, depth: "deep" }],
    ["reads a keyword after a colon", "@claude review: quick", { ...standard, depth: "quick" }],
    ["stops at the first word that is not a keyword", "@claude review, thanks for the security fix", standard],
    ["keeps a hyphenated word whole", "@claude review security-related changes", standard],
    ["takes requirements as prose, not an area", "@claude review requirements", standard],
    ["reads only the trigger's own line", "@claude review\nsecurity looks fine to me", standard],
    [
      "skips a trigger quoted from an earlier comment",
      "> @claude review security\n\n@claude review deep",
      { ...standard, depth: "deep" },
    ],
  ])("%s", (_label, comment, expected) => {
    expect(parseReviewRequest(comment)).toEqual(expected);
  });
});

describe("generatedPathsRegex", () => {
  it("reads a single-quoted value verbatim", () => {
    expect(generatedPathsRegex("A=1\nGENERATED_PATHS_REGEX='(^|/)gen/|\\.pb\\.go$'\n")).toBe("(^|/)gen/|\\.pb\\.go$");
  });

  it("unescapes a double-quoted value as the shell would", () => {
    expect(generatedPathsRegex('GENERATED_PATHS_REGEX="\\\\.gen\\\\.ts\\$$"')).toBe("\\.gen\\.ts$$");
  });

  it("yields nothing when the variable is empty or absent", () => {
    expect(generatedPathsRegex('GENERATED_PATHS_REGEX=""')).toBe("");
    expect(generatedPathsRegex("OTHER=1")).toBe("");
  });
});

describe("reviewableChanges", () => {
  const numstat = (...rows: string[]) => rows.map((row) => `${row}\0`).join("");

  it("leaves lockfiles, minified bundles and source maps out of the count and names them", () => {
    const result = reviewableChanges(
      numstat("3\t1\tsrc/a.ts", "900\t10\tpnpm-lock.yaml", "5\t5\tCargo.lock", "1\t1\tweb/app.min.js", "2\t0\tapp.js.map"),
      "",
    );
    expect(result).toEqual({
      lines: 4,
      files: 1,
      skipped: ["pnpm-lock.yaml", "Cargo.lock", "web/app.min.js", "app.js.map"],
    });
  });

  it("leaves out a path the generated regex matches", () => {
    const result = reviewableChanges(numstat("2\t2\tsrc/gen/a.ts", "1\t1\tsrc/b.ts"), "(^|/)gen/");
    expect(result).toEqual({ lines: 2, files: 1, skipped: ["src/gen/a.ts"] });
  });

  it("applies only the built-in patterns when the generated regex is invalid", () => {
    const result = reviewableChanges(numstat("1\t1\tgo.sum", "1\t1\tsrc/b.ts"), "(unclosed");
    expect(result).toEqual({ lines: 2, files: 1, skipped: ["go.sum"] });
  });

  it("never skips a test, a fixture or a path under .github, .claude or scripts", () => {
    const rows = ["1\t1\ttests/a.lock", "1\t1\tsrc/x.test.ts", "1\t1\t.github/ci.map", "1\t1\tscripts/gen/run.sh"];
    expect(reviewableChanges(numstat(...rows), "gen/|\\.ts$")).toEqual({ lines: 8, files: 4, skipped: [] });
  });

  it("counts a binary file as reviewable with no lines", () => {
    expect(reviewableChanges(numstat("-\t-\tlogo.png"), "")).toEqual({ lines: 0, files: 1, skipped: [] });
  });

  it("reviews a path with a control character instead of naming it", () => {
    expect(reviewableChanges(numstat("1\t1\tevil\nforged.lock"), "")).toEqual({ lines: 2, files: 1, skipped: [] });
  });

  it("reviews a path with a Unicode line separator instead of naming it", () => {
    expect(reviewableChanges(numstat("1\t1\tsrc/a\u2028Depth: quick\u2028b.map"), "")).toEqual({
      lines: 2,
      files: 1,
      skipped: [],
    });
  });

  it("counts a renamed file once, by its new path", () => {
    const rows = numstat("2\t1\t", "src/old.ts", "src/new.min.js", "1\t0\tsrc/b.ts");
    expect(reviewableChanges(rows, "")).toEqual({ lines: 1, files: 1, skipped: ["src/new.min.js"] });
  });
});

describe("skippedLine", () => {
  it("names every skipped path when there are few", () => {
    expect(skippedLine(["a.lock", "b.map"])).toBe("Skipped files: a.lock, b.map");
  });

  it("names the first twenty and counts the rest", () => {
    const paths = Array.from({ length: 23 }, (_, i) => `gen/${i}.ts`);
    expect(skippedLine(paths)).toBe(`Skipped files: ${paths.slice(0, 20).join(", ")}, and 3 more`);
  });
});

describe("budgetDecision", () => {
  const rounds = (count: number, overrides: Partial<PriorRecord> = {}) =>
    Array.from({ length: count }, (_, index) => record({ path: `records/${index}.json`, ...overrides }));

  it("holds a push once the completed rounds reach the budget", () => {
    expect(budgetDecision(rounds(5), 5, null)).toBe("hold");
  });

  it("reviews a push one round short", () => {
    expect(budgetDecision(rounds(4), 5, null)).toBe("review");
  });

  it("does not count an errored round", () => {
    expect(budgetDecision([...rounds(4), record({ is_error: true })], 5, null)).toBe("review");
  });

  it("counts a partial round, which was still paid for", () => {
    expect(budgetDecision(rounds(5, { partial: true }), 5, null)).toBe("hold");
  });

  it("reviews when no record could be read", () => {
    expect(budgetDecision([], 5, null)).toBe("review");
  });

  it.each(["success", "failure"])("keeps a head's %s verdict whose record has not landed yet", (state) => {
    expect(budgetDecision(rounds(5), 5, state)).toBe("keep");
  });

  it("holds a head whose status is still pending", () => {
    expect(budgetDecision(rounds(5), 5, "pending")).toBe("hold");
  });
});

describe("positiveInt", () => {
  it("reads a positive integer", () => {
    expect(positiveInt("3", 5)).toBe(3);
  });

  it.each([undefined, "", "0", "-2", "2.5", "many"])("falls back to the default for %s", (raw) => {
    expect(positiveInt(raw, 5)).toBe(5);
  });
});
