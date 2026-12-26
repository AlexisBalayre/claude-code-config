import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { workflowBlock } from "../fixtures/workflow-script";

const script = workflowBlock("claude-review-base-change.yml", "run");
const workflowPath = "../../../../.github/workflows/claude-review-base-change.yml";
const workflow = readFileSync(new URL(workflowPath, import.meta.url), "utf8");

const OLDER = "2025-12-31T00:00:00Z";
const SINCE_RUN = "2026-01-02T00:00:00Z";

function status(target_url: string | null, state = "success", created_at = OLDER) {
  return { context: "claude-review", state, created_at, target_url };
}

/**
 * The statuses the workflow posts on PR 1's head, which holds `held` newest
 * first, with `gh`'s `--jq` run by jq.
 */
function posts(held: ReturnType<typeof status>[], action = "edited", headRepo = "o/r"): string[] {
  const dir = mkdtempSync(join(tmpdir(), "base-change-"));
  const log = join(dir, "log");
  const statuses = join(dir, "statuses.json");
  writeFileSync(statuses, JSON.stringify(held));
  writeFileSync(log, "");
  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh
case "$2" in
  */actions/runs/*) echo 2026-01-01T00:00:00Z ;;
  */statuses?per_page=100) exec jq -r "$4" "${statuses}" ;;
  *) echo "$*" >> "${log}" ;;
esac
`,
  );
  chmodSync(join(dir, "gh"), 0o755);
  const run = spawnSync("bash", ["-eo", "pipefail", "-c", script], {
    encoding: "utf8",
    env: {
      PATH: `${dir}:${process.env.PATH ?? ""}`,
      ACTION: action,
      SHA: "abc",
      PR: "1",
      BASE_FROM: action === "edited" ? "feature/parent" : "",
      HEAD_REPO: headRepo,
      GITHUB_REPOSITORY: "o/r",
      GITHUB_RUN_ID: "7",
      RUN_URL: "https://github.com/o/r/actions/runs/7",
    },
  });
  expect(run.status, run.stderr).toBe(0);
  return readFileSync(log, "utf8").split("\n").filter(Boolean);
}

function expectPending(posted: string[], description: string): void {
  const [post, ...rest] = posted;
  expect(rest).toEqual([]);
  expect(post).toContain("state=pending");
  expect(post).toContain(`description=${description}`);
  expect(post).toContain("target_url=https://github.com/o/r/actions/runs/7?pr=1");
}

const RETARGETED = "base changed from feature/parent; comment @claude review full";
const PUSHED = "head pushed from a fork; comment @claude review full";

describe("the retarget workflow", () => {
  it("leaves a status this PR posted since the retarget", () => {
    expect(posts([status("u?pr=1", "success", SINCE_RUN)])).toEqual([]);
  });

  it.each(["u?pr=2", "u?pr=11", null])("marks a same-repo head pending over a status whose link is %s", (link) => {
    expectPending(posts([status(link, "success", SINCE_RUN)]), RETARGETED);
  });

  it.each([[[status("u?pr=1")]], [[status(null)]], [[]]])("marks a fork head pending over %j", (held) => {
    expectPending(posts(held, "edited", "fork/r"), RETARGETED);
  });

  it.each(["u?pr=2", "u?pr=11"])("leaves a fork head whose latest status is another PR's: %s", (link) => {
    expect(posts([status(link), status("u?pr=1")], "edited", "fork/r")).toEqual([]);
  });

  it.each(["u?pr=1", null])("marks a fork push back to a success whose link is %s", (link) => {
    expectPending(posts([status(link), status("u?pr=1", "pending")], "synchronize", "fork/r"), PUSHED);
  });

  it("marks a fork head holding a success when the PR is reopened", () => {
    expectPending(posts([status("u?pr=1")], "reopened", "fork/r"), PUSHED);
  });

  it("reads claude-review statuses only", () => {
    const other = { ...status("u?pr=2", "pending", SINCE_RUN), context: "ci" };
    expectPending(posts([other, status("u?pr=1")], "synchronize", "fork/r"), PUSHED);
  });

  it.each([
    ["no status", []],
    ["a pending one", [status("u?pr=1", "pending"), status("u?pr=1")]],
    ["a failure", [status("u?pr=1", "failure")]],
    ["another PR's success", [status("u?pr=2")]],
    ["a success this PR posted since the push", [status("u?pr=1", "success", SINCE_RUN)]],
  ])("writes nothing on a fork push to a head holding %s", (_, held) => {
    expect(posts(held, "synchronize", "fork/r")).toEqual([]);
  });

  // The job holds a write token on fork PRs, so it must run nothing of theirs.
  it("runs on pull_request_target with no action, checkout, extra scope or expression in its script", () => {
    expect(workflow).toContain(
      "\non:\n  pull_request:\n    types: [edited]\n  pull_request_target:\n    types: [edited, synchronize, reopened]\n",
    );
    // As a key: `statuses:` holds the same letters.
    expect(workflow).not.toMatch(/^[ -]*uses:/m);
    expect(workflow).not.toContain("checkout@");
    expect(script).not.toMatch(/checkout|git /);
    expect(workflow.match(/^ *permissions:.*(\n {6}.*)*/gm)).toEqual([
      "permissions: {}",
      "    permissions:\n      actions: read\n      statuses: write",
    ]);
    expect(script).not.toContain("${{");
  });

  it("hands the event's action to the script", () => {
    expect(workflow).toMatch(/^ {10}ACTION: \$\{\{ github\.event\.action \}\}$/m);
  });

  it("runs on a change of base and on a fork's push or reopen only", () => {
    expect(workflow).toContain(`    if: >-
      github.actor != 'dependabot[bot]' && (
        (github.event_name == 'pull_request' && github.event.changes.base != null &&
          github.event.pull_request.head.repo.full_name == github.repository) ||
        (github.event_name == 'pull_request_target' && (
          (github.event.action == 'edited' && github.event.changes.base != null) ||
          (github.event.action != 'edited' && github.event.pull_request.head.repo.full_name != github.repository))))
`);
  });
});
