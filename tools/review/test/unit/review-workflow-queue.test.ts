import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const workflow = readFileSync(
  fileURLToPath(new URL("../../../../.github/workflows/claude-code-review.yml", import.meta.url)),
  "utf8",
);
const packed = workflow.replace(/\s+/g, "");

describe("the review workflow's queue", () => {
  it("is held for the whole run, with no job-level group beside it", () => {
    expect(workflow.match(/^ *concurrency:/gm)).toEqual(["concurrency:"]);
    expect(workflow).not.toContain("cancel-in-progress:");
  });

  it("admits only the runs the gate's `if` lets through", () => {
    const gate = /review-gate:.*?if:\|(.*?)runs-on:/.exec(packed)?.[1];
    expect(gate).toContain("github.triggering_actor==github.repository_owner");
    expect(packed).toContain(`group:>-\${{(${gate})&&format('claude-review-{0}',`);
    expect(packed).toContain("||format('claude-review-skipped-{0}',github.run_id)}}");
  });
});
