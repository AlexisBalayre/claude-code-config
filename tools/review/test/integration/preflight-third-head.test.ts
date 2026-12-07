import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");
const NOTE = (path: string) => ` (prior record: ${path} on origin/ci/review-metrics)`;

/** The preflight's outputs for a PR whose `heads` earlier heads were reviewed, the newest one its parent. */
function preflight(heads: number) {
  const dir = mkdtempSync(join(tmpdir(), "preflight-"));
  const repo = mkdtempSync(join(tmpdir(), "preflight-repo-"));
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], {
      cwd: repo,
      encoding: "utf8",
    }).trim();
  const commit = (content: string) => {
    writeFileSync(join(repo, "app.txt"), content);
    git("add", "app.txt");
    git("commit", "-q", "-m", "c");
    return git("rev-parse", "HEAD");
  };
  git("init", "-q", "-b", "pr");
  git("update-ref", "refs/remotes/origin/main", commit("start\n"));
  const prior = commit("one\n");
  const head = commit("two\n");

  git("checkout", "-q", "--orphan", "metrics");
  git("rm", "-rqf", ".");
  mkdirSync(join(repo, "records"));
  for (let index = 1; index <= heads; index++) {
    const record = {
      pr_number: 1,
      commit_sha: index === heads ? prior : String(index).repeat(40),
      timestamp: String(index),
      is_error: false,
      review_depth: "standard",
      review_areas: [],
    };
    writeFileSync(join(repo, "records", `${index}.json`), JSON.stringify(record, null, 2));
  }
  git("add", "records");
  git("commit", "-q", "-m", "records");
  git("update-ref", "refs/remotes/origin/ci/review-metrics", "HEAD");
  git("checkout", "-q", "pr");

  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh\ncase "$*" in *headRefOid*) echo '{"headRefOid":"${head}"}';; *baseRefName*) echo '{"baseRefName":"main"}';; esac\n`,
  );
  chmodSync(join(dir, "gh"), 0o755);
  const { GITHUB_WORKFLOW_REF: _ref, ...env } = process.env;
  const output = join(dir, "output");
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src/review-preflight.script.ts")], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    env: {
      ...env,
      PATH: `${dir}:${env.PATH ?? ""}`,
      GITHUB_WORKSPACE: repo,
      GITHUB_OUTPUT: output,
      REVIEW_PR_NUMBER: "1",
      REVIEW_TRIGGER: "opened",
      REVIEW_COMMENT: "",
      REVIEW_MAX_ROUNDS: "5",
    },
  });
  return { written: readFileSync(output, "utf8"), prior };
}

describe("the preflight's round count", () => {
  it("asks for a full round with the prior record and its delta base after three heads", () => {
    const { written, prior } = preflight(3);
    expect(written).toContain(`mode_line=Mode: full${NOTE("records/3.json")}\n`);
    expect(written).toContain(`delta_base=${prior}\n`);
  });

  it("stays incremental after two", () => {
    const { written, prior } = preflight(2);
    expect(written).toContain(`mode_line=Mode: incremental from ${prior}${NOTE("records/2.json")}\n`);
    expect(written).not.toContain("delta_base=");
  });
});
