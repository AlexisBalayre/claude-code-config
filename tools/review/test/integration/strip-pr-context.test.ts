import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const SCRIPT = resolve(import.meta.dirname, "../../bin/strip-pr-context.sh");

function repository() {
  const repo = mkdtempSync(join(tmpdir(), "strip-"));
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
  const write = (path: string, content: string) => {
    mkdirSync(dirname(join(repo, path)), { recursive: true });
    writeFileSync(join(repo, path), content);
  };
  const commit = () => {
    git("add", "-A");
    git("commit", "-q", "-m", "c");
    return git("rev-parse", "HEAD");
  };
  const strip = (mergeBase: string) =>
    execFileSync("bash", [SCRIPT], { cwd: repo, env: { ...process.env, MERGE_BASE: mergeBase }, stdio: "pipe" });
  git("init", "-q", "-b", "main");
  return { repo, git, write, commit, strip };
}

describe("stripping the PR's startup context", () => {
  it("leaves the base's conventions and no config or shadowing ref from the head", () => {
    const { repo, git, write, commit, strip } = repository();
    write("docs/conventions/core.md", "base\n");
    write("CLAUDE.md", "root\n");
    write("AGENTS.md", "root\n");
    write(".claude/note.json", "{}\n");
    const mergeBase = commit();
    git("update-ref", "refs/remotes/origin/main", mergeBase);

    git("checkout", "-q", "-b", "origin/main");
    write("docs/conventions/core.md", "head\n");
    write("docs/conventions/extra.md", "head\n");
    write("sub/CLAUDE.md", "head\n");
    write("sub/CLAUDE.local.md", "head\n");
    write("sub/AGENTS.md", "head\n");
    write("sub/.claude/note.json", "{}\n");
    write("sub/app.txt", "head\n");
    symlinkSync("../CLAUDE.md", join(repo, "sub/link"));
    const head = commit();
    git("tag", "origin/v1");
    git("update-ref", "refs/origin/main", head);

    strip(mergeBase);

    expect(readFileSync(join(repo, "docs/conventions/core.md"), "utf8")).toBe("base\n");
    for (const gone of [
      "docs/conventions/extra.md",
      "sub/CLAUDE.md",
      "sub/CLAUDE.local.md",
      "sub/AGENTS.md",
      "sub/.claude",
      "sub/link",
    ]) {
      expect(existsSync(join(repo, gone)), gone).toBe(false);
    }
    for (const kept of ["CLAUDE.md", "AGENTS.md", ".claude/note.json", "sub/app.txt"]) {
      expect(existsSync(join(repo, kept)), kept).toBe(true);
    }
    expect(git("for-each-ref", "refs/origin", "refs/heads/origin", "refs/tags/origin")).toBe("");
    expect(git("rev-parse", "origin/main")).toBe(mergeBase);
    // The checkout stays on the PR head, with the head's copies still readable.
    expect(git("rev-parse", "HEAD")).toBe(head);
    expect(git("show", "HEAD:sub/CLAUDE.md")).toBe("head");
  });

  it("keeps HEAD when the head branch is named origin", () => {
    const { git, write, commit, strip } = repository();
    write("app.txt", "base\n");
    const mergeBase = commit();
    git("checkout", "-q", "-b", "origin");

    strip(mergeBase);

    expect(git("rev-parse", "HEAD")).toBe(mergeBase);
  });

  it("drops the head's conventions when the base has none", () => {
    const { repo, write, commit, strip } = repository();
    write("app.txt", "base\n");
    const mergeBase = commit();
    write("docs/conventions/core.md", "head\n");
    commit();

    strip(mergeBase);

    expect(existsSync(join(repo, "docs/conventions"))).toBe(false);
  });

  it("fails on a merge base it cannot resolve, before touching the conventions", () => {
    const { repo, write, commit, strip } = repository();
    write("docs/conventions/core.md", "head\n");
    commit();

    expect(() => strip("")).toThrow();

    expect(existsSync(join(repo, "docs/conventions/core.md"))).toBe(true);
  });
});
