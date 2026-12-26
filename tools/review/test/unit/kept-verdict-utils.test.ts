import { readFileSync } from "node:fs";

import {
  hasOwnVerdict,
  keepVerdict,
  keptDescription,
  minorOnlyPush,
  minorRanges,
  onlyMinorLines,
} from "@src/kept-verdict.utils";
import type { PriorRecord } from "@src/preflight.utils";
import { describe, expect, it } from "vitest";

const BEFORE = "0123456789abcdef0123456789abcdef01234567";

describe("keptDescription", () => {
  it("names the old head and ends with its count text", () => {
    // ready-check's own test reads the same file, so the two sides cannot drift apart.
    const fixture = new URL("../fixtures/kept-verdict.txt", import.meta.url);
    expect(keptDescription(BEFORE, "no blocking issues")).toBe(readFileSync(fixture, "utf8").trim());
    expect(keptDescription(BEFORE, "2 important finding(s)")).toBe(`Verdict kept from ${BEFORE}; 2 important finding(s)`);
  });

  it("keeps the reviewed head, and the count alone after the last semicolon, when the verdict was kept already", () => {
    const earlier = "a".repeat(40);
    expect(keptDescription(BEFORE, `Verdict kept from ${earlier}; 2 important finding(s)`)).toBe(
      `Verdict kept from ${earlier}; 2 important finding(s)`,
    );
    expect(keptDescription(BEFORE, "Verdict kept from aaaaaaa; 2 important finding(s)")).toBe(
      "Verdict kept from aaaaaaa; 2 important finding(s)",
    );
  });
});

describe("minorRanges", () => {
  const nit = (file: string | null, line: string | null) => ({ tag: "nit", file, line });

  it("lists the nit ranges of a round with no important", () => {
    const record = {
      findings: [nit("a.ts", "4"), nit("b.ts", "10-12"), { tag: "pre-existing", file: "c", line: "1" }],
      prior_importants: [{ status: "resolved" }],
    };
    expect(minorRanges(record)).toEqual([
      { file: "a.ts", from: 4, to: 4 },
      { file: "b.ts", from: 10, to: 12 },
    ]);
  });

  it("is no base when the round listed an important or left an earlier one unresolved", () => {
    expect(minorRanges({ findings: [{ tag: "important" }], prior_importants: [] })).toBeNull();
    expect(minorRanges({ findings: [], prior_importants: [{ status: "unresolved" }] })).toBeNull();
  });

  it("is no base when a nit has no file or a line it cannot read", () => {
    expect(minorRanges({ findings: [nit(null, "4")], prior_importants: [] })).toBeNull();
    expect(minorRanges({ findings: [nit("a", null)], prior_importants: [] })).toBeNull();
    expect(minorRanges({ findings: [nit("a", "4, 9")], prior_importants: [] })).toBeNull();
    expect(minorRanges({ findings: [nit("a", "9-4")], prior_importants: [] })).toBeNull();
  });

  it("is no base when a nit spans more than twenty lines", () => {
    expect(minorRanges({ findings: [nit("a", "1-20")], prior_importants: [] })).toEqual([
      { file: "a", from: 1, to: 20 },
    ]);
    expect(minorRanges({ findings: [nit("a", "1-21")], prior_importants: [] })).toBeNull();
    expect(minorRanges({ findings: [nit("a", "1-99999")], prior_importants: [] })).toBeNull();
  });

  it("is no base for a record without findings", () => {
    expect(minorRanges({})).toBeNull();
    expect(minorRanges(null)).toBeNull();
  });
});

describe("onlyMinorLines", () => {
  const minors = [{ file: "a.ts", from: 10, to: 12 }];
  const diff = (file: string, hunk: string, extra = "") =>
    `diff --git a/${file} b/${file}\n${extra}index 1..2 100644\n--- a/${file}\n+++ b/${file}\n${hunk}\n-x\n+y\n`;

  it("accepts a hunk that rewrites lines inside a range", () => {
    expect(onlyMinorLines(diff("a.ts", "@@ -10,3 +10,2 @@"), minors)).toBe(true);
    expect(onlyMinorLines(diff("a.ts", "@@ -11 +11 @@"), minors)).toBe(true);
  });

  it("accepts an empty delta", () => {
    expect(onlyMinorLines("", minors)).toBe(true);
  });

  it("refuses a hunk outside the range, in another file or spanning past it", () => {
    expect(onlyMinorLines(diff("a.ts", "@@ -13 +13 @@"), minors)).toBe(false);
    expect(onlyMinorLines(diff("a.ts", "@@ -9,2 +9,2 @@"), minors)).toBe(false);
    expect(onlyMinorLines(diff("a.ts", "@@ -11,3 +11,3 @@"), minors)).toBe(false);
    expect(onlyMinorLines(diff("b.ts", "@@ -11 +11 @@"), minors)).toBe(false);
  });

  it("refuses a pure insertion, wherever it lands", () => {
    expect(onlyMinorLines(diff("a.ts", "@@ -10,0 +11 @@"), minors)).toBe(false);
    expect(onlyMinorLines(diff("a.ts", "@@ -10,0 +11,400 @@"), minors)).toBe(false);
  });

  it("refuses a hunk that adds more lines than it removes", () => {
    expect(onlyMinorLines(diff("a.ts", "@@ -11 +11,400 @@"), minors)).toBe(false);
    expect(onlyMinorLines(diff("a.ts", "@@ -11 +11,2 @@"), minors)).toBe(false);
    expect(onlyMinorLines(diff("a.ts", "@@ -10,3 +10,4 @@"), minors)).toBe(false);
  });

  it("accepts a hunk that removes more lines than it adds", () => {
    expect(onlyMinorLines(diff("a.ts", "@@ -10,3 +10,2 @@"), minors)).toBe(true);
    expect(onlyMinorLines(diff("a.ts", "@@ -11 +10,0 @@"), minors)).toBe(true);
  });

  it("refuses a hunk in a second file even when the first is inside", () => {
    expect(onlyMinorLines(diff("a.ts", "@@ -11 +11 @@") + diff("a.ts", "@@ -40 +40 @@"), minors)).toBe(false);
  });

  it("refuses a rename, a new or deleted file, a mode change and a binary file", () => {
    for (const extra of ["new file mode 100644\n", "deleted file mode 100644\n", "old mode 100644\nnew mode 100755\n", "rename from a.ts\n"]) {
      expect(onlyMinorLines(diff("a.ts", "@@ -11 +11 @@", extra), minors)).toBe(false);
    }
    expect(onlyMinorLines("diff --git a/a.ts b/a.ts\nBinary files a/a.ts and b/a.ts differ\n", minors)).toBe(false);
    expect(onlyMinorLines("diff --git a/a.ts b/c.ts\n@@ -11 +11 @@\n", minors)).toBe(false);
  });

  it("refuses a hunk header it cannot read", () => {
    expect(onlyMinorLines("diff --git a/a.ts b/a.ts\n@@ garbage @@\n", minors)).toBe(false);
  });
});

describe("hasOwnVerdict", () => {
  const review = (state: string, description = "no blocking issues", link = "u?pr=1") => ({ state, description, link });
  const CARRIED = `Verdict kept from ${BEFORE}; no blocking issues`;
  const own = (state: string | null, description?: string, link?: string) =>
    hasOwnVerdict(state === null ? null : review(state, description, link), CARRIED, "1");

  it("is true for a head with a success, failure or error claude-review state", () => {
    expect(own("success")).toBe(true);
    expect(own("failure")).toBe(true);
    expect(own("error")).toBe(true);
  });

  it("is false for a pending state or none", () => {
    expect(own("pending")).toBe(false);
    expect(own(null)).toBe(false);
  });

  it("is false for the very status this carry would post", () => {
    expect(own("success", CARRIED)).toBe(false);
  });

  it("is true for a verdict kept from another head", () => {
    expect(own("success", "Verdict kept from aaaaaaa; no blocking issues")).toBe(true);
  });

  it("is false for a verdict posted for another PR", () => {
    expect(own("success", undefined, "u?pr=2")).toBe(false);
    expect(own("failure", undefined, "u?pr=11")).toBe(false);
  });

  it("is true for a verdict whose link names no PR: it is not known to be another's", () => {
    expect(own("success", undefined, "u")).toBe(true);
    expect(own("success", undefined, "")).toBe(true);
  });
});

describe("keepVerdict", () => {
  const HEAD = "fedcba9876543210fedcba9876543210fedcba98";
  const beforeStatusFor = (description: string, target_url: string | null) =>
    JSON.stringify({ statuses: [{ context: "claude-review", state: "success", description, target_url }] });
  const LINK = "https://github.com/owner/repo/actions/runs/6";
  const BEFORE_STATUS = beforeStatusFor("no blocking issues", `${LINK}?pr=1`);
  const NIT_DIFF = "diff --git a/a.ts b/a.ts\n@@ -4 +4 @@\n-old\n+new\n";
  const record = (): PriorRecord => ({
    path: "records/1.json",
    commit_sha: BEFORE,
    timestamp: "2026-08-01T00:00:00.000Z",
    is_error: false,
    partial: false,
    minors: [{ file: "a.ts", from: 4, to: 4 }],
  });
  // The two carry paths differ only in how they clear the push; the guards before it are shared.
  const paths: [string, (before: string) => boolean][] = [
    ["rebase-only", () => true],
    [
      "fast-forward",
      (before) =>
        minorOnlyPush({
          before,
          head: HEAD,
          records: [record()],
          git: (...args) => (args[0] === "rev-list" ? "" : NIT_DIFF),
          gitOk: () => true,
        }),
    ],
  ];

  const run = (
    samePush: (before: string) => boolean,
    opts: {
      headReview?: { state: string; description: string; link: string } | null;
      after?: string;
      before?: string;
      beforeStatus?: string;
      reviewedOnBase?: (sha: string) => boolean;
    } = {},
  ) => {
    const calls: string[][] = [];
    const kept = keepVerdict({
      head: HEAD,
      before: opts.before ?? BEFORE,
      after: "after" in opts ? opts.after : HEAD,
      repository: "owner/repo",
      runId: "7",
      pr: "1",
      gh: (...args) => {
        calls.push(args);
        return opts.beforeStatus ?? BEFORE_STATUS;
      },
      headReview: () => ("headReview" in opts ? (opts.headReview ?? null) : null),
      fetchBefore: () => true,
      samePush,
      reviewedOnBase: opts.reviewedOnBase ?? (() => true),
      movedBase: () => null,
    });
    const posts = calls.filter((call) => call.includes("POST"));
    return { kept, posts };
  };

  describe.each(paths)("on a %s push", (_name, samePush) => {
    it("posts the old head's verdict on the head", () => {
      const { kept, posts } = run(samePush);
      expect(kept).toBe(true);
      expect(posts).toHaveLength(1);
      expect(posts[0]).toContain(`repos/owner/repo/statuses/${HEAD}`);
      expect(posts[0]).toContain(`description=Verdict kept from ${BEFORE}; no blocking issues`);
      expect(posts[0]).toContain("target_url=https://github.com/owner/repo/actions/runs/7?pr=1");
    });

    it("posts nothing over a head that has a verdict of its own", () => {
      for (const state of ["success", "failure", "error"]) {
        const headReview = { state, description: "1 important finding(s)", link: `${LINK}?pr=1` };
        const { kept, posts } = run(samePush, { headReview });
        expect(kept).toBe(false);
        expect(posts).toEqual([]);
      }
    });

    it("posts over a pending head, or one whose verdict was posted for another PR", () => {
      const pending = { state: "pending", description: "waiting", link: `${LINK}?pr=1` };
      const foreign = { state: "success", description: "no blocking issues", link: `${LINK}?pr=2` };
      for (const headReview of [pending, foreign]) {
        expect(run(samePush, { headReview }).kept).toBe(true);
      }
    });

    it("posts again when the head's status is this carry's own, so a re-run keeps it for free", () => {
      const own = { state: "success", description: `Verdict kept from ${BEFORE}; no blocking issues`, link: `${LINK}?pr=1` };
      const { kept, posts } = run(samePush, { headReview: own });
      expect(kept).toBe(true);
      expect(posts).toHaveLength(1);
    });

    it("names the reviewed head when the old head's verdict was kept too, and re-runs free", () => {
      const description = "Verdict kept from aaaaaaa; no blocking issues";
      const beforeStatus = beforeStatusFor(description, `${LINK}?pr=1`);
      for (const headReview of [null, { state: "success", description, link: `${LINK}?pr=1` }]) {
        const { kept, posts } = run(samePush, { beforeStatus, headReview });
        expect(kept).toBe(true);
        expect(posts[0]).toContain(`description=${description}`);
      }
    });

    it("posts nothing from a verdict posted for another PR, or for none it names", () => {
      for (const link of [`${LINK}?pr=2`, `${LINK}?pr=11`, LINK, null]) {
        const { kept, posts } = run(samePush, { beforeStatus: beforeStatusFor("no blocking issues", link) });
        expect(kept).toBe(false);
        expect(posts).toEqual([]);
      }
    });

    it("posts nothing when the event is not this push", () => {
      expect(run(samePush, { after: BEFORE }).kept).toBe(false);
      expect(run(samePush, { before: HEAD }).kept).toBe(false);
      expect(run(samePush, { before: "not-a-sha" }).kept).toBe(false);
    });
  });

  it("asks for the round of the head the verdict was reviewed on, and posts nothing without one", () => {
    const asked: string[] = [];
    const reviewedOnBase = (sha: string) => asked.push(sha) === 0;
    const beforeStatus = beforeStatusFor("Verdict kept from aaaaaaa; no blocking issues", `${LINK}?pr=1`);
    expect(run(() => true, { reviewedOnBase }).posts).toEqual([]);
    expect(run(() => true, { reviewedOnBase, beforeStatus }).posts).toEqual([]);
    expect(asked).toEqual([BEFORE, "aaaaaaa"]);
  });

  it("posts nothing when the push is not cleared", () => {
    const { kept, posts } = run(() => false);
    expect(kept).toBe(false);
    expect(posts).toEqual([]);
  });
});

describe("minorOnlyPush", () => {
  const HEAD = "fedcba9876543210fedcba9876543210fedcba98";
  const NIT_ONLY = "diff --git a/a.ts b/a.ts\n@@ -4 +4 @@\n-old\n+new\n";
  const record = (extra: Partial<PriorRecord> = {}): PriorRecord => ({
    path: "records/1.json",
    commit_sha: BEFORE,
    timestamp: "2026-08-01T00:00:00.000Z",
    is_error: false,
    partial: false,
    minors: [{ file: "a.ts", from: 4, to: 4 }],
    ...extra,
  });
  const run = (opts: { records?: PriorRecord[]; ancestor?: boolean; merges?: string; diff?: string } = {}) => {
    const calls: string[][] = [];
    const answer = minorOnlyPush({
      before: BEFORE,
      head: HEAD,
      records: opts.records ?? [record()],
      git: (...args) => {
        calls.push(args);
        return args[0] === "rev-list" ? (opts.merges ?? "") : (opts.diff ?? NIT_ONLY);
      },
      gitOk: (...args) => {
        calls.push(args);
        return opts.ancestor ?? true;
      },
    });
    return { answer, calls };
  };

  it("accepts a fast-forward push that rewrites only the nit lines", () => {
    expect(run().answer).toBe(true);
  });

  it("reads the diff with no context, no renames and no external diff", () => {
    const diff = run().calls.find((call) => call[0] === "diff");
    expect(diff).toEqual(["diff", "-U0", "--no-color", "--no-ext-diff", "--no-renames", BEFORE, HEAD]);
  });

  it("refuses a push that touches a line outside the nits", () => {
    expect(run({ diff: "diff --git a/a.ts b/a.ts\n@@ -9 +9 @@\n-x\n+y\n" }).answer).toBe(false);
    expect(run({ diff: "diff --git a/b.ts b/b.ts\n@@ -4 +4 @@\n-x\n+y\n" }).answer).toBe(false);
  });

  it("refuses a merge in the range", () => {
    expect(run({ merges: "aaaaaaa" }).answer).toBe(false);
  });

  it("refuses when the old head is not an ancestor of the head", () => {
    expect(run({ ancestor: false }).answer).toBe(false);
  });

  it("refuses without a record of the old head's own", () => {
    expect(run({ records: [] }).answer).toBe(false);
    expect(run({ records: [record({ commit_sha: "other" })] }).answer).toBe(false);
  });

  it("refuses when the old head's round was partial, errored or listed an important", () => {
    expect(run({ records: [record({ partial: true })] }).answer).toBe(false);
    expect(run({ records: [record({ is_error: true })] }).answer).toBe(false);
    expect(run({ records: [record({ minors: null })] }).answer).toBe(false);
  });

  it("refuses when the head has a record of its own", () => {
    expect(run({ records: [record(), record({ commit_sha: HEAD, minors: [] })] }).answer).toBe(false);
  });
});
