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
  skip?: string;
  draft?: boolean;
  body?: string;
  /** The repository the PR's head lives in. */
  head?: string;
  postReview?: string;
  action?: string;
  /** The repository variable REVIEW_APP_BOT. */
  appBot?: string;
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
    repository: "o/r",
    event_name: event,
    event:
      event === "pull_request"
        ? {
            action: run.action ?? "opened",
            pull_request: {
              draft: run.draft ?? false,
              head: { repo: { full_name: run.head ?? "o/r" } },
              author_association: run.association,
            },
          }
        : { issue: { pull_request: {} }, comment: { body: run.body ?? "@claude review", author_association: run.association } },
  };
  const needs = {
    "review-gate": { result: "success", outputs: { skip: run.skip ?? "false", admitted: run.admitted ?? "" } },
    "post-review": { result: run.postReview ?? "success" },
  };
  const evaluate = new Function("github", "vars", "needs", "contains", "fromJSON", "always", `return Boolean(${script})`);
  return evaluate(
    github,
    { REVIEW_ALLOW_WRITE_ACTORS: run.variable ?? "", REVIEW_APP_BOT: run.appBot ?? "" },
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

  it.each(["claude-review", "post-review"])("never runs %s when the gate skipped", (job) => {
    for (const set of ["", variable]) {
      const run = { association: "COLLABORATOR", variable: set, skip: "true" };
      expect(runs(job, { ...run, actor: "owner" })).toBe(false);
      expect(runs(job, { ...run, actor: "writer", admitted: "writer" })).toBe(false);
    }
  });

  it.each(["", "true"])("gates no draft push and no comment without the mention, variable '%s'", (set) => {
    for (const actor of ["owner", "writer"]) {
      const run = { actor, association: "COLLABORATOR", variable: set };
      expect(runs("review-gate", { ...run, event: "pull_request", draft: true })).toBe(false);
      expect(runs("review-gate", { ...run, event: "issue_comment", body: "lgtm" })).toBe(false);
    }
  });

  it("skips a writer's push from a fork, and takes their comment", () => {
    const run = { actor: "writer", association: "COLLABORATOR", variable, head: "writer/r" };
    expect(runs("review-gate", { ...run, event: "pull_request" })).toBe(false);
    expect(runs("review-gate", { ...run, event: "issue_comment" })).toBe(true);
  });

  it("persists a writer's record, and runs for nothing the poster skipped", () => {
    const run = { actor: "writer", association: "COLLABORATOR", variable };
    expect(runs("persist-metrics", run)).toBe(true);
    expect(runs("persist-metrics", { ...run, actor: "stranger", association: "NONE", postReview: "skipped" })).toBe(false);
  });
});

const BOT = "agents[bot]";

describe("the review's jobs for the App bot of REVIEW_APP_BOT", () => {
  const bot = { event: "pull_request", actor: BOT, association: "NONE", appBot: BOT } as const;

  it.each(["opened", "ready_for_review"])("run for a PR it %s, and for the owner's re-run", (action) => {
    for (const triggering of [BOT, "owner"]) {
      for (const job of JOBS) {
        expect(runs(job, { ...bot, action, triggering, admitted: triggering }), `${job} ${triggering}`).toBe(true);
      }
    }
  });

  it("run no paid job for anyone else's re-run, even with write access", () => {
    for (const variable of ["", "true"]) {
      const run = { ...bot, variable, triggering: "writer" };
      expect(runs("review-gate", run)).toBe(false);
      // A re-run of the job alone keeps the gate's earlier admission.
      for (const job of ["claude-review", "post-review"]) {
        expect(runs(job, { ...run, admitted: BOT }), job).toBe(false);
      }
    }
  });

  it.each([
    ["another bot", { actor: "other[bot]" }],
    ["an unset variable", { appBot: "" }],
    ["its comment", { event: "issue_comment" }],
    ["its push", { action: "synchronize" }],
    ["a draft", { draft: true }],
    ["a head in a fork", { head: "outsider/r" }],
  ] as const)("gate nothing for %s", (_, change) => {
    for (const variable of ["", "true"]) {
      expect(runs("review-gate", { ...bot, variable, ...change })).toBe(false);
    }
  });

  it.each([
    ["push", { action: "synchronize" }],
    ["comment", { event: "issue_comment" }],
    ["reopening", { action: "reopened" }],
  ] as const)("gate nothing for its %s, whatever the association", (_, change) => {
    for (const variable of ["", "true"]) {
      for (const association of ["OWNER", "MEMBER", "COLLABORATOR", "CONTRIBUTOR", "FIRST_TIME_CONTRIBUTOR", "NONE"]) {
        expect(runs("review-gate", { ...bot, variable, association, ...change }), `${variable} ${association}`).toBe(false);
      }
    }
  });

  it("leave a writer's push to the write-actor clause", () => {
    const push = { ...bot, actor: "writer", association: "COLLABORATOR", variable: "true", action: "synchronize" };
    expect(runs("review-gate", push)).toBe(true);
  });

  it("gives the action's bot allowance to that bot alone, and reads the ticket of its PR", () => {
    expect(WORKFLOW).toContain(
      "\n          allowed_bots: ${{ github.actor == vars.REVIEW_APP_BOT && vars.REVIEW_APP_BOT || '' }}\n",
    );
    expect(WORKFLOW.match(/allowed_bots:/g)).toHaveLength(1);
    expect(WORKFLOW).toContain(
      "(github.event.pull_request.user.login || github.event.issue.user.login) == vars.REVIEW_APP_BOT",
    );
  });
});

function script(name: string): string {
  const block = new RegExp(`\\n {6}- name: ${name}\\n[\\s\\S]*?\\n {8}run: \\|\\n((?: {10}.*\\n|\\n)+)`).exec(WORKFLOW)?.[1];
  if (!block) throw new Error(`no run block in ${name}`);
  return block.replace(/^ {10}/gm, "");
}

const GH = `#!/bin/sh
echo "$*" >> "$STUB/calls"
case "$1 $2" in
  "pr checkout") : > "$STUB/checked-out" ;;
  "api repos/o/r/collaborators/owner/permission" | "api repos/o/r/collaborators/admin/permission") echo admin ;;
  "api repos/o/r/collaborators/writer/permission") echo write ;;
  "api repos/o/r/collaborators/reader/permission") echo read ;;
  "api repos/o/r/collaborators/outage/permission") echo 'gh: Server Error (HTTP 502)' >&2; exit 1 ;;
  *) echo '{"message":"Not Found"}'; echo 'gh: Not Found (HTTP 404)' >&2; exit 1 ;;
esac
`;

/** Runs the gate's "Check write access" script, then "Checkout PR head", for a PR of `o/r`, owned by `owner`. */
function gate(actor: string, triggering = actor, appBot = "") {
  const stub = mkdtempSync(join(tmpdir(), "gate-"));
  writeFileSync(join(stub, "gh"), GH);
  chmodSync(join(stub, "gh"), 0o755);
  writeFileSync(join(stub, "output"), "");
  writeFileSync(join(stub, "calls"), "");
  const outputs = () => readFileSync(join(stub, "output"), "utf8").split("\n").filter(Boolean);
  const step = (name: string, env: Record<string, string>) =>
    spawnSync("bash", ["-e", "-c", script(name)], {
      env: { PATH: `${stub}:${process.env.PATH}`, STUB: stub, GITHUB_REPOSITORY: "o/r", GITHUB_OUTPUT: join(stub, "output"), ...env },
      encoding: "utf8",
    });
  let run = step("Check write access", { ACTOR: actor, TRIGGERING_ACTOR: triggering, OWNER: "owner", APP_BOT: appBot });
  // A failed step ends the job.
  if (run.status === 0) {
    run = step("Checkout PR head", { PR_NUMBER: "7", REFUSED: outputs().includes("refused=true") ? "true" : "" });
  }
  return {
    failed: run.status !== 0,
    outputs: outputs(),
    checkedOut: existsSync(join(stub, "checked-out")),
    asked: readFileSync(join(stub, "calls"), "utf8").includes("/permission"),
  };
}

describe("the gate's write access check", () => {
  it("checks the owner's run out without asking the API", () => {
    expect(gate("owner")).toEqual({ failed: false, outputs: [], checkedOut: true, asked: false });
  });

  it.each([
    ["writer", "writer"],
    ["admin", "admin"],
    ["owner", "writer"],
    ["writer", "owner"],
    ["writer", "admin"],
  ])("admits %s, started by %s", (actor, triggering) => {
    expect(gate(actor, triggering)).toEqual({ failed: false, outputs: [`admitted=${triggering}`], checkedOut: true, asked: true });
  });

  it.each([
    ["reader", "reader"],
    ["stranger", "stranger"],
    ["writer", "reader"],
    ["reader", "writer"],
    ["owner", "reader"],
    ["reader", "owner"],
  ])("skips %s, started by %s, before the checkout", (actor, triggering) => {
    expect(gate(actor, triggering)).toEqual({ failed: false, outputs: ["refused=true", "skip=true"], checkedOut: false, asked: true });
  });

  it.each([BOT, "owner"])("admits the App bot's run, started by %s, without asking the API", (triggering) => {
    const admitted = { failed: false, outputs: [`admitted=${triggering}`], checkedOut: true, asked: false };
    expect(gate(BOT, triggering, BOT)).toEqual(admitted);
  });

  it.each([
    [BOT, "writer", BOT],
    [BOT, BOT, ""],
    ["other[bot]", "other[bot]", BOT],
  ])("asks the API for %s, started by %s, with REVIEW_APP_BOT '%s'", (actor, triggering, appBot) => {
    expect(gate(actor, triggering, appBot)).toMatchObject({ outputs: ["refused=true", "skip=true"], asked: true });
  });

  it("fails the run when the API cannot say", () => {
    expect(gate("outage")).toEqual({ failed: true, outputs: [], checkedOut: false, asked: true });
  });

  it("runs first, and hands its admission to the later jobs", () => {
    expect(WORKFLOW).toMatch(/\n {4}steps:\n(?: {6}#.*\n)* {6}- name: Check write access\n {8}id: access\n/);
    for (const line of [
      "      admitted: ${{ steps.access.outputs.admitted }}",
      "          REFUSED: ${{ steps.access.outputs.refused }}",
      "          ACTOR: ${{ github.actor }}",
      "          TRIGGERING_ACTOR: ${{ github.triggering_actor }}",
      "          OWNER: ${{ github.repository_owner }}",
      "          APP_BOT: ${{ vars.REVIEW_APP_BOT }}",
    ]) {
      expect(WORKFLOW).toContain(`\n${line}\n`);
    }
  });
});
