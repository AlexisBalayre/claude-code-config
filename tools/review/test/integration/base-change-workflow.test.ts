import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { workflowBlock } from "../fixtures/workflow-script";

const script = workflowBlock("claude-review-base-change.yml", "run");

/**
 * The statuses the workflow posts when PR 1 is retargeted and its head then has
 * one claude-review status with this link, with `gh`'s `--jq` run by jq.
 */
function posts(target_url: string | null): string[] {
  const dir = mkdtempSync(join(tmpdir(), "base-change-"));
  const log = join(dir, "log");
  const statuses = join(dir, "statuses.json");
  const status = { context: "claude-review", state: "success", created_at: "2026-01-02T00:00:00Z", target_url };
  writeFileSync(statuses, JSON.stringify([status]));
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
      SHA: "abc",
      PR: "1",
      BASE_FROM: "feature/parent",
      HEAD_REPO: "o/r",
      GITHUB_REPOSITORY: "o/r",
      GITHUB_RUN_ID: "7",
      RUN_URL: "https://github.com/o/r/actions/runs/7",
    },
  });
  expect(run.status, run.stderr).toBe(0);
  return readFileSync(log, "utf8").split("\n").filter(Boolean);
}

describe("the retarget workflow", () => {
  it("leaves a status this PR posted since the retarget", () => {
    expect(posts("u?pr=1")).toEqual([]);
  });

  it.each(["u?pr=2", "u?pr=11", null])("marks the head pending over a status whose link is %s", (link) => {
    const [post, ...rest] = posts(link);
    expect(rest).toEqual([]);
    expect(post).toContain("state=pending");
    expect(post).toContain("target_url=https://github.com/o/r/actions/runs/7?pr=1");
  });
});
