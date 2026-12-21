import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const WORKFLOW = readFileSync(resolve(import.meta.dirname, "../../../../.github/workflows/claude-code-review.yml"), "utf8");

interface Run {
  event?: "pull_request" | "issue_comment";
  actor: string;
  /** Who started this attempt; the actor unless it is a re-run. */
  triggering?: string;
  association: string;
  variable?: string;
  /** What the gate's outputs say, for the jobs after it. */
  admitted?: string;
}

/** A job's `if:`, evaluated as the expression GitHub reads. */
function runs(job: string, run: Run): boolean {
  const condition = new RegExp(`\\n  ${job}:\\n[\\s\\S]*?\\n    if: \\|\\n((?: {6}.*\\n)+)`).exec(WORKFLOW)?.[1];
  if (!condition) throw new Error(`no if: in ${job}`);
  const script = condition.replace(/needs\.([a-z-]+)/g, 'needs["$1"]').replace(/\.(?=[a-z_])/g, "?.");
  const event = run.event ?? "issue_comment";
  const github = {
    actor: run.actor,
    triggering_actor: run.triggering ?? run.actor,
    repository_owner: "owner",
    event_name: event,
    event:
      event === "pull_request"
        ? { pull_request: { draft: false, author_association: run.association } }
        : { issue: { pull_request: {} }, comment: { body: "@claude review", author_association: run.association } },
  };
  const needs = {
    "review-gate": { result: "success", outputs: { skip: "false", admitted: run.admitted ?? "" } },
    "post-review": { result: "success" },
  };
  const evaluate = new Function("github", "vars", "needs", "contains", "fromJSON", "always", `return Boolean(${script})`);
  return evaluate(
    github,
    { REVIEW_ALLOW_WRITE_ACTORS: run.variable ?? "" },
    needs,
    (haystack: string | string[], needle: string) => haystack.includes(needle),
    JSON.parse,
    () => true,
  ) as boolean;
}

const JOBS = ["review-gate", "claude-review", "post-review", "persist-metrics"];

describe("the review's jobs without REVIEW_ALLOW_WRITE_ACTORS", () => {
  it.each(["", "false", "1"])("run for the owner alone when it is '%s'", (variable) => {
    for (const job of JOBS) {
      for (const event of ["pull_request", "issue_comment"] as const) {
        for (const actor of ["owner", "writer"]) {
          for (const triggering of ["owner", "writer"]) {
            for (const association of ["OWNER", "COLLABORATOR", "NONE"]) {
              const run = { event, actor, triggering, association, variable, admitted: triggering };
              expect(runs(job, run), `${job} ${JSON.stringify(run)}`).toBe(actor === "owner" && triggering === "owner");
            }
          }
        }
      }
    }
  });
});

describe("the review's jobs with REVIEW_ALLOW_WRITE_ACTORS", () => {
  const variable = "true";

  it.each(["pull_request", "issue_comment"] as const)("gates a %s by the payload's association", (event) => {
    const admits = (association: string) => runs("review-gate", { event, actor: "writer", association, variable });
    expect(["OWNER", "MEMBER", "COLLABORATOR"].map(admits)).toEqual([true, true, true]);
    expect(["CONTRIBUTOR", "FIRST_TIME_CONTRIBUTOR", "NONE"].map(admits)).toEqual([false, false, false]);
    expect(runs("review-gate", { event, actor: "owner", association: "NONE", variable })).toBe(true);
  });

  it.each(["claude-review", "post-review"])("runs %s for whom the gate admitted in this attempt, or the owner", (job) => {
    const run = { actor: "writer", association: "COLLABORATOR", variable };
    expect(runs(job, { ...run, admitted: "writer" })).toBe(true);
    // A re-run of the job alone keeps the gate's earlier outputs.
    expect(runs(job, { ...run, admitted: "writer", triggering: "other" })).toBe(false);
    expect(runs(job, run)).toBe(false);
    expect(runs(job, { actor: "owner", association: "OWNER", variable })).toBe(true);
    // The owner re-running a failed job of a writer's run.
    expect(runs(job, { ...run, admitted: "writer", triggering: "owner" })).toBe(true);
  });
});

const STEP = /\n {6}- name: Checkout PR head\n {8}id: pr-head\n[\s\S]*?\n {8}run: \|\n((?: {10}.*\n|\n)+)/.exec(WORKFLOW)?.[1];

const GH = `#!/bin/sh
echo "$*" >> "$STUB/calls"
case "$1 $2" in
  "pr checkout") : > "$STUB/checked-out" ;;
  "api repos/o/r/collaborators/owner/permission" | "api repos/o/r/collaborators/admin/permission") echo admin ;;
  "api repos/o/r/collaborators/writer/permission") echo write ;;
  "api repos/o/r/collaborators/reader/permission") echo read ;;
  *) echo '{"message":"Not Found"}'; exit 1 ;;
esac
`;

/** Runs the gate's "Checkout PR head" script for a PR of `o/r`, whose owner is `owner`. */
function gate(actor: string, triggering = actor) {
  if (!STEP) throw new Error("no run block in the pr-head step");
  const stub = mkdtempSync(join(tmpdir(), "gate-"));
  writeFileSync(join(stub, "gh"), GH);
  chmodSync(join(stub, "gh"), 0o755);
  writeFileSync(join(stub, "output"), "");
  writeFileSync(join(stub, "calls"), "");
  const run = spawnSync("bash", ["-e", "-c", STEP.replace(/^ {10}/gm, "")], {
    env: {
      PATH: `${stub}:${process.env.PATH}`,
      STUB: stub,
      ACTOR: actor,
      TRIGGERING_ACTOR: triggering,
      OWNER: "owner",
      PR_NUMBER: "7",
      GITHUB_REPOSITORY: "o/r",
      GITHUB_OUTPUT: join(stub, "output"),
    },
    encoding: "utf8",
  });
  expect(run.status, run.stderr).toBe(0);
  return {
    outputs: readFileSync(join(stub, "output"), "utf8").split("\n").filter(Boolean),
    checkedOut: existsSync(join(stub, "checked-out")),
    asked: readFileSync(join(stub, "calls"), "utf8").includes("/permission"),
  };
}

describe("the gate's write access check", () => {
  it("checks the owner's run out without asking the API", () => {
    expect(gate("owner")).toEqual({ outputs: [], checkedOut: true, asked: false });
  });

  it.each([
    ["writer", "writer"],
    ["admin", "admin"],
    ["owner", "writer"],
    ["writer", "admin"],
  ])("admits %s, started by %s", (actor, triggering) => {
    expect(gate(actor, triggering)).toEqual({ outputs: [`admitted=${triggering}`], checkedOut: true, asked: true });
  });

  it.each([
    ["reader", "reader"],
    ["stranger", "stranger"],
    ["writer", "reader"],
    ["reader", "writer"],
    ["owner", "reader"],
  ])("skips %s, started by %s, before the checkout", (actor, triggering) => {
    expect(gate(actor, triggering)).toEqual({ outputs: ["skip=true"], checkedOut: false, asked: true });
  });

  it("is handed both actors and the owner by the runner", () => {
    for (const line of [
      "ACTOR: ${{ github.actor }}",
      "TRIGGERING_ACTOR: ${{ github.triggering_actor }}",
      "OWNER: ${{ github.repository_owner }}",
    ]) {
      expect(WORKFLOW).toContain(`\n          ${line}\n`);
    }
  });
});
