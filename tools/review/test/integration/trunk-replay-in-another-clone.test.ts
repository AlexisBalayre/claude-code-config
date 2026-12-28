import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { replayOnTrunk } from "@src/rebase-only.utils";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");
const ENV = {
  TMPDIR: process.env.TMPDIR,
  PATH: process.env.PATH,
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_AUTHOR_NAME: "t",
  GIT_AUTHOR_EMAIL: "t@t",
  GIT_COMMITTER_NAME: "t",
  GIT_COMMITTER_EMAIL: "t@t",
};

let root: string;
let gate: string;
let model: string;
let prior: string;
let mergeBase: string;
let replay: string;

function git(cwd: string, ...args: string[]): string {
  return execFileSync("git", args, { cwd, encoding: "utf8", env: ENV }).trim();
}

function commit(file: string): string {
  writeFileSync(join(gate, file), `${file}\n`);
  git(gate, "add", file);
  git(gate, "commit", "-qm", file);
  return git(gate, "rev-parse", "HEAD");
}

function rebuild(expected: string) {
  return spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src/replay-rebuild.script.ts")], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    // Another runner's identity and clock must not reach the SHA.
    env: {
      ...ENV,
      GIT_AUTHOR_NAME: "elsewhere",
      GIT_AUTHOR_DATE: "@1000000000 +0000",
      GIT_COMMITTER_DATE: "@1000000000 +0000",
      GITHUB_WORKSPACE: model,
      REPLAY_PRIOR: prior,
      REPLAY_SHA: expected,
      MERGE_BASE: mergeBase,
    },
  });
}

// The preflight on the gate clone, with `reviewed` as the PR's one reviewed head.
function preflight(reviewed: string): string {
  git(gate, "checkout", "-q", "--orphan", "metrics");
  git(gate, "rm", "-rfq", ".");
  mkdirSync(join(gate, "records"));
  const record = { pr_number: 1, commit_sha: reviewed, timestamp: "2026-01-01T00:00:00Z", base_ref: "main" };
  writeFileSync(join(gate, "records/1.json"), JSON.stringify(record, null, 2));
  git(gate, "add", "records");
  git(gate, "commit", "-qm", "record");
  git(gate, "update-ref", "refs/remotes/origin/ci/review-metrics", "HEAD");
  git(gate, "checkout", "-q", "pr");
  git(gate, "branch", "-qD", "metrics");

  const dir = mkdtempSync(join(root, "preflight-"));
  const head = git(gate, "rev-parse", "HEAD");
  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh\ncase "$*" in\n*headRefOid*) echo '{"headRefOid":"${head}"}' ;;\n*baseRefName*) echo '{"baseRefName":"main"}' ;;\nesac\n`,
    { mode: 0o755 },
  );
  const output = join(dir, "output.txt");
  const script = join(PACKAGE_DIR, "src/review-preflight.script.ts");
  const run = spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [script], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    env: {
      ...ENV,
      PATH: `${dir}:${process.env.PATH}`,
      GITHUB_WORKSPACE: gate,
      GITHUB_OUTPUT: output,
      REVIEW_PR_NUMBER: "1",
      REVIEW_TRIGGER: "opened",
    },
  });
  expect(run.status, run.stdout + run.stderr).toBe(0);
  return readFileSync(output, "utf8");
}

beforeAll(() => {
  root = mkdtempSync(join(tmpdir(), "trunk-replay-"));
  gate = join(root, "gate");
  model = join(root, "model");
  git(root, "init", "-q", "-b", "main", gate);
  commit("root");
  git(gate, "checkout", "-q", "-b", "pr");
  prior = commit("first");
  git(gate, "checkout", "-q", "main");
  mergeBase = commit("trunk");
  git(gate, "update-ref", "refs/remotes/origin/main", mergeBase);
  git(gate, "checkout", "-q", "pr");
  git(gate, "merge", "-q", "--no-edit", "main");
  commit("second");
  // Cloned before the replay, so the clone cannot have copied it.
  git(root, "clone", "-q", "--no-local", "-b", "pr", gate, model);
  replay = replayOnTrunk({ cwd: gate, baseRef: "main", prior, mergeBase }) ?? "";
}, 60_000);

afterAll(() => rmSync(root, { recursive: true, force: true }));

describe("the preflight's trunk replay in the model job's clone", () => {
  it("is rebuilt under the same SHA, and the delta resolves from it", () => {
    expect(() => git(model, "cat-file", "-e", replay)).toThrow();
    const run = rebuild(replay);
    expect(run.status, run.stdout + run.stderr).toBe(0);
    expect(git(model, "diff", "--name-only", `${replay}..HEAD`)).toBe("second");
  });

  it("fails the job when the rebuild does not give the gate's SHA", () => {
    const run = rebuild("1".repeat(40));
    expect(run.status).toBe(1);
    expect(run.stdout).toContain("::error::");
  });
});

describe("the preflight's replay outputs", () => {
  it("name the prior head and the replay after a trunk merge", () => {
    const output = preflight(prior);
    expect(output).toContain(`replay_prior=${prior}\n`);
    expect(output).toContain(`replay_sha=${replay}\n`);
    expect(output).toContain(`Mode: incremental from ${replay} `);
  });

  it("are absent when no merge follows the reviewed head", () => {
    const reviewed = git(gate, "rev-parse", "HEAD~1");
    const output = preflight(reviewed);
    expect(output).toContain(`Mode: incremental from ${reviewed} `);
    expect(output).not.toContain("replay_");
  });
});
