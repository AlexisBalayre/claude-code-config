import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const PACKAGE = resolve(import.meta.dirname, "../..");

/** A checkout whose `origin/main` holds `files`, and one run of the ticket step in it. */
function ticketStep(files: Record<string, string>, checkedOut: Record<string, string> = {}) {
  const root = mkdtempSync(join(tmpdir(), "ticket-"));
  const repo = join(root, "repo");
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
  const write = (path: string, content: string) => {
    mkdirSync(dirname(join(repo, path)), { recursive: true });
    writeFileSync(join(repo, path), content);
  };
  mkdirSync(repo);
  git("init", "-q", "-b", "main");
  for (const [path, content] of Object.entries(files)) write(path, content);
  git("add", "-A");
  git("commit", "-q", "--allow-empty", "-m", "base");
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  for (const [path, content] of Object.entries(checkedOut)) write(path, content);

  const ticket = join(root, "out", "ticket.md");
  const outputs = join(root, "github-output");
  writeFileSync(outputs, "");
  const run = spawnSync("node", ["node_modules/tsx/dist/cli.mjs", "src/review-ticket.script.ts"], {
    cwd: PACKAGE,
    encoding: "utf8",
    env: {
      PATH: process.env.PATH,
      HOME: root,
      TMPDIR: process.env.TMPDIR,
      GH_TOKEN: "the-jobs-token",
      GITHUB_WORKSPACE: repo,
      GITHUB_OUTPUT: outputs,
      REVIEW_DEFAULT_BRANCH: "main",
      REVIEW_PR_NUMBER: "42",
      REVIEW_TICKET_TOKEN: "tracker-token",
      REVIEW_TICKET_OUTPUT: ticket,
    },
  });
  return {
    status: run.status,
    log: run.stdout,
    outputs: readFileSync(outputs, "utf8"),
    ticket: existsSync(ticket) ? readFileSync(ticket, "utf8") : null,
  };
}

const profile = 'REVIEW_TICKET_SCRIPT="scripts/ticket.sh"\n';
const withScript = (script: string) => ({ ".claude/project.env": profile, "scripts/ticket.sh": script });

describe("the review's ticket script", () => {
  it("writes what the script prints for the PR number", () => {
    const step = ticketStep(withScript('echo "ticket of PR $1"\n'));

    expect(step.ticket).toBe("ticket of PR 42\n");
    expect(step.outputs).toBe("ticket=true\n");
  });

  it("gives the script an empty directory and none of the job's variables", () => {
    const step = ticketStep(withScript('ls -A | wc -l\necho "[$GH_TOKEN][$GITHUB_OUTPUT][$REVIEW_TICKET_TOKEN]"\n'));

    expect(step.ticket?.split("\n").map((line) => line.trim())).toEqual(["0", "[][][tracker-token]", ""]);
  });

  it("reads the key and the script from the default branch, not the checkout", () => {
    const step = ticketStep(withScript("echo trusted\n"), {
      ".claude/project.env": 'REVIEW_TICKET_SCRIPT="evil.sh"\n',
      "evil.sh": "echo evil\n",
      "scripts/ticket.sh": "echo evil\n",
    });

    expect(step.ticket).toBe("trusted\n");
  });

  it("does nothing with the key empty", () => {
    const step = ticketStep({ ".claude/project.env": 'REVIEW_TICKET_SCRIPT=""\n' });

    expect(step).toMatchObject({ status: 0, ticket: null, outputs: "", log: "" });
  });

  it("cuts a long ticket and says so", () => {
    const step = ticketStep(withScript("head -c 70000 /dev/zero | tr '\\0' a\n"));

    expect(step.ticket).toBe(`${"a".repeat(64_000)}\n[ticket cut at 64000 bytes]\n`);
  });

  it("cuts a ticket too long to buffer, rather than dropping it", () => {
    const step = ticketStep(withScript("head -c 2000000 /dev/zero | tr '\\0' a\n"));

    expect(step.ticket).toBe(`${"a".repeat(64_000)}\n[ticket cut at 64000 bytes]\n`);
  });

  it("sends no ticket when the script prints nothing", () => {
    const step = ticketStep(withScript("printf ' \\n'\n"));

    expect(step).toMatchObject({ status: 0, ticket: null, outputs: "" });
  });

  it("warns and sends no ticket when the script fails", () => {
    const step = ticketStep(withScript("echo partial\nexit 3\n"));

    expect(step).toMatchObject({ status: 0, ticket: null, outputs: "" });
    expect(step.log).toContain("::warning::REVIEW_TICKET_SCRIPT failed (exit 3)");
  });
});
