import { carryOwnerCuts, standingMarkers } from "@src/owner-cut.utils";
import { describe, expect, it } from "vitest";

// Composed, so no file holds a marker line a worker could not have written.
const marker = (verb: "cut" | "overrule", rest: string) => `review-${verb}: ${rest}`;

const conversation = (body: string, over: object = {}) =>
  JSON.stringify({ comments: [{ authorAssociation: "OWNER", includesCreatedEdit: false, body, ...over }] });

describe("standingMarkers", () => {
  it("reads each marker line of the owner's comment", () => {
    const body = ["Deciding:", marker("cut", "a.ts:10 #400"), marker("overrule", "`b.ts:2-4` as intended")].join("\r\n");
    expect([...standingMarkers(conversation(body))]).toEqual([
      ["a.ts:10", "cut"],
      ["b.ts:2-4", "overruled"],
    ]);
  });

  it.each([
    ["someone who is not the owner", conversation(marker("cut", "a.ts:10 #400"), { authorAssociation: "COLLABORATOR" })],
    ["an edited comment", conversation(marker("cut", "a.ts:10 #400"), { includesCreatedEdit: true })],
    ["a quoted line", conversation(`> ${marker("cut", "a.ts:10 #400")}`)],
    ["a cut that names no issue", conversation(marker("cut", "a.ts:10"))],
  ])("ignores %s", (_label, view) => {
    expect(standingMarkers(view).size).toBe(0);
  });

  it("refuses an answer that is no conversation", () => {
    expect(() => standingMarkers("{}")).toThrow();
  });
});

describe("carryOwnerCuts", () => {
  const open = { file: "a.ts", line: "10", description: "the finding", status: "unresolved" as const };
  const cut = { ...open, status: "resolved" as const, resolution: "cut" as const };
  const overruled = { ...open, status: "resolved" as const, resolution: "overruled" as const };
  const records = [{ timestamp: "1", prior_importants: [cut] }];
  const standing = new Map([["a.ts:10", "cut" as const]]);

  it("restores an entry the model dropped", () => {
    expect(carryOwnerCuts([], records, standing)).toEqual([cut]);
  });

  it("closes again an entry the model reopened", () => {
    expect(carryOwnerCuts([open], records, standing)).toEqual([cut]);
  });

  it("carries an overrule as the marker names it", () => {
    const recorded = [{ timestamp: "1", prior_importants: [overruled] }];
    expect(carryOwnerCuts([], recorded, new Map([["a.ts:10", "overruled" as const]]))).toEqual([overruled]);
  });

  it("takes the newest record's text", () => {
    const newer = { ...cut, description: "newer" };
    const both = [{ timestamp: "2", prior_importants: [newer] }, ...records];
    expect(carryOwnerCuts([], both, standing)).toEqual([newer]);
  });

  it("reopens an entry the model closed once no marker names it", () => {
    expect(carryOwnerCuts([cut], records, new Map())).toEqual([{ ...open, resolution: null }]);
  });

  it("leaves a first cut and every other entry to the model", () => {
    const fixed = { ...open, line: "3", status: "resolved" as const, resolution: "fixed" as const };
    expect(carryOwnerCuts([cut, fixed], [], standing)).toEqual([cut, fixed]);
    expect(carryOwnerCuts([open], [], standing)).toEqual([open]);
  });
});
