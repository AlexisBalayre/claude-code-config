import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { profileValue } from "./preflight.utils";

/**
 * Runs the project's `REVIEW_TICKET_SCRIPT`, which prints the ticket of a PR
 * whose tracker is not GitHub's. The key and the script both come from the
 * default branch, never the PR's checkout, and the script gets the PR number
 * as `$1`, an empty directory and no other variable than the three below: not
 * this job's token. A script that fails leaves the review without a ticket.
 */

const MAX_BYTES = 64_000;

function git(...args: string[]): string {
  return execFileSync("git", args, { encoding: "utf8", cwd: process.env.GITHUB_WORKSPACE });
}

/** A file as the default branch holds it, or null when it holds none. */
function onDefaultBranch(path: string): string | null {
  try {
    return git("show", `refs/remotes/origin/${process.env.REVIEW_DEFAULT_BRANCH}:${path}`);
  } catch {
    return null;
  }
}

function main(): void {
  const path = profileValue(onDefaultBranch(".claude/project.env") ?? "", "REVIEW_TICKET_SCRIPT");
  if (path === "") return;
  const script = onDefaultBranch(path);
  if (script === null) {
    process.stdout.write(`::warning::REVIEW_TICKET_SCRIPT ${path} is not on the default branch; no ticket\n`);
    return;
  }
  const run = spawnSync("bash", ["-c", script, "review-ticket", process.env.REVIEW_PR_NUMBER ?? ""], {
    cwd: mkdtempSync(join(tmpdir(), "review-ticket-")),
    env: {
      PATH: process.env.PATH,
      HOME: process.env.HOME,
      REVIEW_TICKET_TOKEN: process.env.REVIEW_TICKET_TOKEN ?? "",
    },
    stdio: ["ignore", "pipe", "inherit"],
    timeout: 60_000,
    killSignal: "SIGKILL",
    maxBuffer: 1024 * 1024,
  });
  // Output past `maxBuffer` kills the script; what was read is still the ticket, to be cut.
  const overflowed = (run.error as NodeJS.ErrnoException | undefined)?.code === "ENOBUFS";
  if (run.status !== 0 && !overflowed) {
    const why = run.error?.message ?? `exit ${run.status ?? run.signal}`;
    process.stdout.write(`::warning::REVIEW_TICKET_SCRIPT failed (${why}); no ticket\n`);
    return;
  }
  if (run.stdout.toString().trim() === "") return;
  const output = process.env.REVIEW_TICKET_OUTPUT ?? "ticket.md";
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, run.stdout.subarray(0, MAX_BYTES));
  if (run.stdout.length > MAX_BYTES) appendFileSync(output, `\n[ticket cut at ${MAX_BYTES} bytes]\n`);
  appendFileSync(process.env.GITHUB_OUTPUT ?? "preflight-output.txt", "ticket=true\n");
}

main();
