import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const SCRIPT = resolve(import.meta.dirname, "../../bin/strip-pr-context.sh");

describe("stripping the PR's startup context", () => {
  it("leaves the base's conventions and no config or shadowing ref from the head", () => {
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

    git("init", "-q", "-b", "main");
    write("docs/conventions/core.md", "base\n");
    write("CLAUDE.md", "root\n");
    write(".claude/settings.json", "{}\n");
    const mergeBase = commit();
    git("update-ref", "refs/remotes/origin/main", mergeBase);

    git("checkout", "-q", "-b", "origin/main");
    write("docs/conventions/core.md", "head\n");
    write("docs/conventions/extra.md", "head\n");
    write("sub/CLAUDE.md", "head\n");
    write("sub/CLAUDE.local.md", "head\n");
    write("sub/.claude/settings.json", "{}\n");
    write("sub/app.txt", "head\n");
    symlinkSync("../CLAUDE.md", join(repo, "sub/link"));
    const head = commit();
    git("tag", "origin/v1");

    execFileSync("bash", [SCRIPT], { cwd: repo, env: { ...process.env, MERGE_BASE: mergeBase } });

    expect(readFileSync(join(repo, "docs/conventions/core.md"), "utf8")).toBe("base\n");
    for (const gone of ["docs/conventions/extra.md", "sub/CLAUDE.md", "sub/CLAUDE.local.md", "sub/.claude", "sub/link"]) {
      expect(existsSync(join(repo, gone)), gone).toBe(false);
    }
    for (const kept of ["CLAUDE.md", ".claude/settings.json", "sub/app.txt"]) {
      expect(existsSync(join(repo, kept)), kept).toBe(true);
    }
    expect(git("for-each-ref", "refs/heads/origin", "refs/tags/origin")).toBe("");
    expect(git("rev-parse", "origin/main")).toBe(mergeBase);
    // The checkout stays on the PR head, with the head's copies still readable.
    expect(git("rev-parse", "HEAD")).toBe(head);
    expect(git("show", "HEAD:sub/CLAUDE.md")).toBe("head");
  });
});
