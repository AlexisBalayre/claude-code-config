import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { replayOnTrunk } from "@src/rebase-only.utils";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");
const ENV = {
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
      GIT_COMMITTER_DATE: "@1000000000 +0000",
      GITHUB_WORKSPACE: model,
      REPLAY_PRIOR: prior,
      REPLAY_SHA: expected,
      MERGE_BASE: mergeBase,
    },
  });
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
});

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
