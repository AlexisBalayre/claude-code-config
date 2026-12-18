import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const BIN = resolve(import.meta.dirname, "../../bin");

const scratch = () => realpathSync(mkdtempSync(join(tmpdir(), "guard-")));

const repo = scratch();
const git = (...args: string[]) =>
  execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], { cwd: repo });
git("init", "-q");
mkdirSync(join(repo, "sub"));
writeFileSync(join(repo, "sub/a.txt"), "a\n");
git("add", "-A");
git("commit", "-q", "-m", "first");
writeFileSync(join(repo, "sub/a.txt"), "b\n");

function guard(args: string[], cwd = repo, env: Record<string, string> = {}) {
  return spawnSync(join(BIN, "git-guard/git"), args, {
    cwd,
    encoding: "utf8",
    env: { ...process.env, GITHUB_WORKSPACE: repo, ...env },
  });
}

describe("git-guard", () => {
  it.each([
    ["status", "--short"],
    ["diff", "HEAD~0..HEAD"],
    ["log", "--oneline", "-1"],
    ["show", "HEAD:sub/a.txt"],
    ["rev-parse", "HEAD"],
    ["rev-list", "--count", "HEAD"],
    ["merge-base", "HEAD", "HEAD"],
  ])("runs git %s", (...args) => {
    expect(guard(args).status).toBe(0);
  });

  it("reads the whole tree from a subdirectory", () => {
    expect(guard(["status", "--porcelain"], join(repo, "sub")).stdout).toBe(" M sub/a.txt\n");
  });

  it.each([
    [["push"]],
    [["config", "--list"]],
    [["-C", "/tmp", "status"]],
    [["-c", "core.pager=id", "log"]],
    [["--git-dir=/tmp", "status"]],
    [["diff", "--no-index", "sub/a.txt", "sub/a.txt"]],
    [["diff", "/etc/hosts", "/dev/null"]],
    [["diff", "../outside", "sub/a.txt"]],
    [["diff", "sub/..", ".."]],
    [["log", "--output=x"]],
    [["show", "--outp=x"]],
    [[]],
  ])("refuses git %j", (args: string[]) => {
    const { status, stderr } = guard(args);
    expect(status).toBe(126);
    expect(stderr).toContain("git-guard: refused");
  });

  it("refuses a read from outside the checkout", () => {
    const { status, stderr } = guard(["status"], scratch());
    expect(status).toBe(126);
    expect(stderr).toContain("not inside the checkout");
  });

  it("refuses a sibling directory that shares the checkout's prefix", () => {
    const sibling = `${repo}-other`;
    mkdirSync(sibling);
    const { status, stderr } = guard(["status"], sibling);
    expect(status).toBe(126);
    expect(stderr).toContain("not inside the checkout");
  });

  it("reads the checkout's repository from inside a nested one", () => {
    const outer = scratch();
    execFileSync("git", ["init", "-q"], { cwd: outer });
    execFileSync("git", ["init", "-q", "nested"], { cwd: outer });
    const { stdout } = guard(["rev-parse", "--git-dir"], join(outer, "nested"), { GITHUB_WORKSPACE: outer });
    expect(stdout.trim()).toBe(join(outer, ".git"));
  });

  it("ignores the user's git config", () => {
    const home = scratch();
    writeFileSync(join(home, ".gitconfig"), "[diff]\n\tnoprefix = true\n");
    expect(guard(["diff"], repo, { HOME: home }).stdout).toContain("+++ b/sub/a.txt");
  });

  it("ignores an inherited git environment", () => {
    const inherited = {
      GIT_DIR: "/nonexistent",
      GIT_CONFIG_COUNT: "1",
      GIT_CONFIG_KEY_0: "diff.noprefix",
      GIT_CONFIG_VALUE_0: "true",
      GIT_EXTERNAL_DIFF: "false",
    };
    const { status, stdout } = guard(["diff"], repo, inherited);
    expect(status).toBe(0);
    expect(stdout).toContain("+++ b/sub/a.txt");
  });
});

describe("the launcher", () => {
  it("starts the pinned binary with git-guard first on PATH and GH_REPO set", () => {
    const pinned = join(scratch(), "claude");
    writeFileSync(pinned, '#!/usr/bin/env bash\ncommand -v git\necho "$GH_REPO $*"\n');
    chmodSync(pinned, 0o755);
    const { stdout } = spawnSync(join(BIN, "claude-guarded.sh"), ["-p", "two words"], {
      encoding: "utf8",
      env: { ...process.env, CLAUDE_PINNED: pinned, GITHUB_REPOSITORY: "owner/repo" },
    });
    expect(stdout).toBe(`${realpathSync(BIN)}/git-guard/git\nowner/repo -p two words\n`);
  });
});
