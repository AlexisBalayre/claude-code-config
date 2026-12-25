import { describe, expect, it } from "vitest";

import { preflight, type Run } from "../fixtures/preflight-run";

const profile = (text: string) => ({ ".claude/project.env": text });
const KEY = profile('REVIEW_HOLD_READY_PUSHES="true"\n');
const REVIEWED = { skip: false, reviews: true, posts: [] };

/** The preflight on a push to a ready PR, the key set on the default branch. */
const pushed = (options: Run = {}) => preflight({ trigger: "synchronize", main: KEY, ...options });

// Each case spawns git and the preflight, which a loaded machine stretches past
// vitest's 5 s default.
describe("a push with REVIEW_HOLD_READY_PUSHES", { timeout: 90_000 }, () => {
  it.each([
    ["no profile", { main: {} }],
    ["the key unset", { main: profile("GIT_TRUNK=main\n") }],
    ["a value other than true", { main: profile("REVIEW_HOLD_READY_PUSHES=1\n") }],
    ["a value that cannot be read", { main: profile("REVIEW_HOLD_READY_PUSHES='true'x\n") }],
    ["the key only on a base that is not the default branch", { main: {}, base: KEY }],
    ["the key only on the PR's own branch", { main: {}, change: (_git, write) => write(KEY) }],
  ] satisfies [string, Run][])("is reviewed with %s", (_label, options) => {
    expect(pushed(options)).toEqual(REVIEWED);
  });

  it.each([
    ["a PR with no round", {}],
    ["a PR whose only round errored", { reviewed: "errored" }],
    ["a PR with a completed round", { reviewed: "completed" }],
    ["a head another PR's review passed", { headState: "success", headPr: 2 }],
    ["a head whose passing status names no PR", { headState: "success", headPr: null }],
    ["a head whose review failed", { headState: "failure" }],
    ["a head with a pending status", { headState: "pending" }],
  ] satisfies [string, Run][])("is held, with no model review, on %s", (_label, options) => {
    const run = pushed(options);
    expect(run.skip).toBe(true);
    expect(run.reviews).toBe(false);
    expect(run.posts).toHaveLength(1);
    expect(run.posts[0]).toContain("state=pending");
    expect(run.posts[0]).toContain("description=Not reviewed: held after a push; comment @claude review to run it ");
  });

  it("leaves the verdict a head already holds", () => {
    expect(pushed({ headState: "success" })).toEqual({ skip: true, reviews: false, posts: [] });
  });

  it.each(["rebase", "minor"] as const)("keeps the previous verdict on a %s-only push", (push) => {
    const run = pushed({ push });
    expect(run.skip).toBe(true);
    expect(run.posts).toHaveLength(1);
    expect(run.posts[0]).toContain("state=success");
    expect(run.posts[0]).toContain("description=Verdict kept from ");
  });

  it.each(["comment", "opened", "ready_for_review"])("is no push on %s, which reviews a pending head", (trigger) => {
    expect(pushed({ trigger, headState: "pending" })).toEqual(REVIEWED);
  });
});
