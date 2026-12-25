import { describe, expect, it } from "vitest";

import { preflight, type Run } from "../fixtures/preflight-run";

// The PR's base is `main`: a round recorded on `parent` read another diff.
const OLD = { recordBase: "parent" } satisfies Run;
const HOLD = { ".claude/project.env": 'REVIEW_HOLD_READY_PUSHES="true"\n' };

const states = (posts: string[]) => posts.map((post) => /state=(\w+)/.exec(post)?.[1]);

// Each case spawns git and the preflight, which a loaded machine stretches past
// vitest's 5 s default.
describe("a review after a change of base", { timeout: 90_000 }, () => {
  const push = (options: Run) => preflight({ trigger: "synchronize", push: "commit", ...options });

  it("is incremental on an unchanged base", () => {
    expect(push({})).toMatchObject({ skip: false, reviews: false });
  });

  it.each([
    ["on another base", OLD],
    ["that names no base", { recordBase: null }],
  ] satisfies [string, Run][])("is full after a round %s", (_label, options) => {
    expect(push(options)).toMatchObject({ skip: false, reviews: true });
  });

  const ready = (options: Run) =>
    preflight({ trigger: "ready_for_review", reviewed: "head", headState: "success", ...options });

  it("keeps the verdict of a head reviewed on this base", () => {
    expect(ready({})).toEqual({ skip: true, reviews: false, posts: [] });
  });

  it.each(["success", "failure"])("replaces a %s from the old base before it reviews the head", (headState) => {
    const run = ready({ ...OLD, headState });
    expect(run).toMatchObject({ skip: false, reviews: true });
    expect(states(run.posts)).toEqual(["pending"]);
  });

  it.each([
    ["the budget", { env: { REVIEW_MAX_ROUNDS: "1" } }],
    ["the hold", { main: HOLD }],
  ] satisfies [string, Run][])("leaves no success when %s skips the round", (_label, options) => {
    const run = preflight({ trigger: "synchronize", reviewed: "head", headState: "success", ...OLD, ...options });
    expect(run.skip).toBe(true);
    expect(states(run.posts)).toEqual(["pending", "pending"]);
  });

  it.each([
    ["was on the old base", OLD],
    ["names no base", { recordBase: null }],
  ] satisfies [string, Run][])("drops the success of a head pushed back to, whose round %s", (_label, options) => {
    expect(states(ready({ ...options, newerRound: true }).posts)).toEqual(["pending"]);
  });

  it("drops a kept success whose round was on the old base", () => {
    const description = `Verdict kept from ${"c".repeat(40)}; no blocking issues`;
    const kept = { context: "claude-review", state: "success", target_url: "u?pr=1", description };
    const statusBody = JSON.stringify({ statuses: [kept] });
    const run = ready({ ...OLD, push: "commit", reviewed: undefined, chained: true, newerRound: true, statusBody });
    expect(states(run.posts)).toEqual(["pending"]);
  });

  it.each([
    ["another PR's success", { headPr: 2 }],
    ["a pending status", { headState: "pending" }],
  ] satisfies [string, Run][])("writes nothing over %s", (_label, status) => {
    expect(ready({ ...OLD, ...status })).toMatchObject({ reviews: true, posts: [] });
  });
});

describe("verdict reuse after a change of base", { timeout: 90_000 }, () => {
  const carried = (options: Run) => preflight({ trigger: "synchronize", push: "rebase", ...options });

  const PUSHES = [
    ["a rebase", {}],
    ["a minor-only push", { push: "minor" }],
    ["a kept verdict's next rebase", { chained: true }],
  ] satisfies [string, Run][];

  it.each(PUSHES)("copies the success on %s on an unchanged base", (_label, options) => {
    expect(states(carried(options).posts)).toEqual(["success"]);
  });

  it.each(PUSHES)("copies nothing on %s", (_label, options) => {
    const run = carried({ ...OLD, ...options });
    expect(run.skip).toBe(false);
    expect(states(run.posts)).not.toContain("success");
  });

  it("copies nothing when there is no round to read", () => {
    const run = carried({ noRounds: true });
    expect(run).toMatchObject({ skip: false, posts: [] });
  });

  it("sets the head back to pending when the base moves as the verdict is copied", () => {
    const run = carried({ movedTo: "release" });
    expect(states(run.posts)).toEqual(["success", "pending"]);
    expect(run.posts[1]).toContain("description=base changed from main; comment @claude review full");
  });
});
