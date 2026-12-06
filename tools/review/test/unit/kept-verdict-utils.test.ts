import { keptDescription, minorRanges, onlyMinorLines } from "@src/kept-verdict.utils";
import { describe, expect, it } from "vitest";

const BEFORE = "0123456789abcdef0123456789abcdef01234567";

describe("keptDescription", () => {
  it("names the old head and ends with its count text", () => {
    expect(keptDescription(BEFORE, "no blocking issues")).toBe("Verdict kept from 0123456; no blocking issues");
    expect(keptDescription(BEFORE, "2 important finding(s)")).toBe("Verdict kept from 0123456; 2 important finding(s)");
  });

  it("keeps the count the only text after the last semicolon when the verdict was kept already", () => {
    expect(keptDescription(BEFORE, "Verdict kept from aaaaaaa; 2 important finding(s)")).toBe(
      "Verdict kept from 0123456; 2 important finding(s)",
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
