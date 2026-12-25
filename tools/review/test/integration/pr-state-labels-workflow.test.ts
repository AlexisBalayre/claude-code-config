import { describe, expect, it } from "vitest";
import { workflowBlock } from "../fixtures/workflow-script";

const script = workflowBlock("pr-state-labels.yml", "script");
const AsyncFunction = (async () => {}).constructor as new (
  ...args: string[]
) => (github: unknown, context: unknown, core: unknown) => Promise<void>;

/** The labels the workflow adds to PR 1, whose head has these statuses, newest first. */
async function labels(...statuses: { state: string; target_url: string | null }[]): Promise<string[]> {
  const added: string[] = [];
  const listLabelsForRepo = () => {};
  const listReviews = () => {};
  const names = ["Needs a Review", "Changes Requested", "Approved", "Needs Conflict Resolution"];
  const pr = {
    number: 1,
    state: "open",
    draft: false,
    mergeable: true,
    user: { login: "author" },
    requested_reviewers: [],
    head: { sha: "abc", repo: { full_name: "o/r" } },
  };
  const github = {
    paginate: async (list: unknown) => (list === listLabelsForRepo ? names.map((name) => ({ name })) : []),
    rest: {
      pulls: { get: async () => ({ data: pr }), listReviews },
      repos: {
        listCommitStatusesForRef: async () => ({
          data: statuses.map((status) => ({ context: "claude-review", description: "no blocking issues", ...status })),
        }),
      },
      issues: {
        listLabelsForRepo,
        listLabelsOnIssue: async () => ({ data: [] }),
        addLabels: async (args: { labels: string[] }) => added.push(...args.labels),
      },
    },
  };
  const context = { repo: { owner: "o", repo: "r" }, payload: { pull_request: pr }, actor: "author" };
  const core = { info() {}, notice() {}, warning() {}, setFailed: (message: string) => expect.fail(message) };
  await new AsyncFunction("github", "context", "core", script)(github, context, core);
  return added;
}

describe("the PR state labels", () => {
  const success = (target_url: string | null) => ({ state: "success", target_url });

  it("count a claude-review success posted for this PR", async () => {
    expect(await labels(success("u?pr=1"))).toEqual(["Approved"]);
  });

  it.each(["u?pr=2", "u?pr=11", "u", null])("ignore a success whose link is %s", async (link) => {
    expect(await labels(success(link))).toEqual(["Needs a Review"]);
  });

  it("do not revive an older success under a newer status", async () => {
    expect(await labels({ state: "pending", target_url: "u" }, success("u?pr=1"))).toEqual(["Needs a Review"]);
  });
});
