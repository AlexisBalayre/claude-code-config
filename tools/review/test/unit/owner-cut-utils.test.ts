import { carryOwnerCuts, standingMarkers } from "@src/owner-cut.utils";
import { describe, expect, it } from "vitest";

// Composed, so no file holds a marker line a worker could not have written.
const marker = (verb: "cut" | "overrule", rest: string) => `review-${verb}: ${rest}`;

const conversation = (body: string, over: object = {}) =>
  JSON.stringify({ comments: [{ authorAssociation: "OWNER", includesCreatedEdit: false, body, ...over }] });

describe("standingMarkers", () => {
  it("reads each marker line of the owner's comment", () => {
    const body = ["Deciding:", marker("cut", "a.ts:10 #400"), marker("overrule", "`b.ts:2-4` as intended")].join("\r\n");
    expect(standingMarkers(conversation(body))).toEqual([
      { file: "a.ts", from: 10, to: 10, resolution: "cut" },
      { file: "b.ts", from: 2, to: 4, resolution: "overruled" },
    ]);
  });

  it.each([
    ["in backticks", marker("cut", "`a.ts:12, 40-42` #400")],
    ["bare", marker("cut", "a.ts:12, 40-42 #400")],
    ["with a trailing full stop", marker("cut", "`a.ts:12, 40-42`. #400")],
    ["with a trailing comma", marker("cut", "a.ts:12, 40-42, #400")],
  ])("reads every range of a location list %s", (_label, body) => {
    expect(standingMarkers(conversation(body))).toEqual([
      { file: "a.ts", from: 12, to: 12, resolution: "cut" },
      { file: "a.ts", from: 40, to: 42, resolution: "cut" },
    ]);
  });

  it.each([".", ","])("reads an overrule whose location ends with %s", (punctuation) => {
    expect(standingMarkers(conversation(marker("overrule", `a.ts:10${punctuation}`)))).toEqual([
      { file: "a.ts", from: 10, to: 10, resolution: "overruled" },
    ]);
  });

  it.each([
    ["someone who is not the owner", conversation(marker("cut", "a.ts:10 #400"), { authorAssociation: "COLLABORATOR" })],
    ["an edited comment", conversation(marker("cut", "a.ts:10 #400"), { includesCreatedEdit: true })],
    ["a quoted line", conversation(`> ${marker("cut", "a.ts:10 #400")}`)],
    ["a cut that names no issue", conversation(marker("cut", "a.ts:10"))],
  ])("ignores %s", (_label, view) => {
    expect(standingMarkers(view)).toEqual([]);
  });

  it("refuses an answer that is no conversation", () => {
    expect(() => standingMarkers("{}")).toThrow();
  });
});

describe("carryOwnerCuts", () => {
  const open = { file: "a.ts", line: "10", description: "the finding", status: "unresolved" as const };
  const cut = { ...open, status: "resolved" as const, resolution: "cut" as const };
  const overruled = { ...open, status: "resolved" as const, resolution: "overruled" as const };
  const records = [{ prior_importants: [cut] }];
  const named = (from: number, to = from, file = "a.ts") => [{ file, from, to, resolution: "cut" as const }];
  const standing = named(10);

  it.each([
    ["a line inside the entry's range", "8-12", named(10)],
    ["a range around the entry's line", "10", named(8, 12)],
    ["a line in a later segment of the entry's list", "12, 40-42", named(41)],
  ])("holds an entry a marker names by %s", (_label, line, markers) => {
    const ranged = { ...cut, line };
    expect(carryOwnerCuts([], [{ prior_importants: [ranged] }], markers)).toEqual([ranged]);
  });

  it.each([
    ["another file", named(10, 10, "b.ts")],
    ["lines after it", named(11, 12)],
    ["lines before it", named(8, 9)],
  ])("does not hold an entry for a marker on %s", (_label, markers) => {
    expect(carryOwnerCuts([], records, markers)).toEqual([]);
  });

  it("restores an entry the model dropped", () => {
    expect(carryOwnerCuts([], records, standing)).toEqual([cut]);
  });

  it("closes again an entry the model reopened", () => {
    expect(carryOwnerCuts([open], records, standing)).toEqual([cut]);
  });

  it("carries an overrule as the marker names it", () => {
    const recorded = [{ prior_importants: [overruled] }];
    const markers = [{ file: "a.ts", from: 10, to: 10, resolution: "overruled" as const }];
    expect(carryOwnerCuts([], recorded, markers)).toEqual([overruled]);
  });

  it("holds two findings cut on one line", () => {
    const second = { ...cut, description: "another defect" };
    expect(carryOwnerCuts([], [...records, { prior_importants: [second] }], standing)).toEqual([cut, second]);
  });

  it("keeps a different open finding on a cut's line", () => {
    const other = { ...open, description: "another defect" };
    expect(carryOwnerCuts([other], records, standing)).toEqual([other, cut]);
  });

  it.each([
    ["unresolved", { ...open, line: "14" }],
    ["cut", { ...cut, line: "14" }],
  ])("replaces a copy returned %s on a moved line", (_label, moved) => {
    expect(carryOwnerCuts([moved], records, standing)).toEqual([cut]);
  });

  it("keeps the first cut of another finding on a held cut's line", () => {
    const other = { ...cut, description: "another defect" };
    expect(carryOwnerCuts([other], records, standing)).toEqual([other, cut]);
  });

  it.each([
    ["no line", { line: null }],
    ["free text for a line", { line: "whole file" }],
    ["no file", { file: null }],
  ])("leaves the model's cut on an entry with %s, which no marker can name", (_label, over) => {
    const unnameable = { ...cut, ...over };
    expect(carryOwnerCuts([unnameable], [], [])).toEqual([unnameable]);
  });

  it("pairs entries with no description by their line", () => {
    const bare = { ...cut, description: null };
    const other = { ...open, line: "3", description: null };
    expect(carryOwnerCuts([other], [{ prior_importants: [bare] }], standing)).toEqual([other, bare]);
  });

  it("does not close an entry a record left open", () => {
    expect(carryOwnerCuts([open], [{ prior_importants: [open] }], standing)).toEqual([open]);
  });

  it("skips a record with no list", () => {
    expect(carryOwnerCuts([], [{ prior_importants: null }, ...records], standing)).toEqual([cut]);
  });

  it("reopens an entry the model closed once no marker names it", () => {
    expect(carryOwnerCuts([cut], records, [])).toEqual([{ ...open, resolution: null }]);
  });

  it("leaves a first cut and every other entry to the model", () => {
    const fixed = { ...open, line: "3", status: "resolved" as const, resolution: "fixed" as const };
    expect(carryOwnerCuts([cut, fixed], [], standing)).toEqual([cut, fixed]);
    expect(carryOwnerCuts([open], [], standing)).toEqual([open]);
  });
});
