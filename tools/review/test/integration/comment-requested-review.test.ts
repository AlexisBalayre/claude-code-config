import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

function verdict(findings: object[] = []): string {
  return JSON.stringify({
    reviewers_spawned: ["correctness"],
    reviewers_returned: ["correctness"],
    review_mode: "full",
    incremental_from_sha: null,
    prior_importants: [],
    findings,
    refuted_findings: [],
    process_issues: [],
  });
}

// No file, so the poster lists it in the review body without diffing anything.
const IMPORTANT = {
  file: null,
  line: null,
  area: "correctness",
  confidence: "high",
  tag: "important",
  rule: null,
  description: "the description",
  body: null,
  suggestion: null,
};

/**
 * Runs a review script as the workflow does, with `gh` stubbed to log each call
 * and to answer `pr view` with `comments`, in a checkout whose metrics branch
 * holds `records`; returns what it handed on.
 */
function runScript(script: string, env: Record<string, string>, comments: object[] = [], records: string[] = []) {
  const dir = mkdtempSync(join(tmpdir(), "review-tooling-"));
  const ghLog = join(dir, "gh.log");
  const view = join(dir, "view.json");
  writeFileSync(view, JSON.stringify({ comments }));
  writeFileSync(join(dir, "gh"), `#!/bin/sh\nif [ "$1" = pr ]; then cat "${view}"; else cat >> "${ghLog}"; echo '{}'; fi\n`);
  chmodSync(join(dir, "gh"), 0o755);
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], { cwd: dir });
  git("init", "-q");
  mkdirSync(join(dir, "records"));
  records.forEach((record, index) => writeFileSync(join(dir, "records", `${index}.json`), record));
  if (records.length > 0) {
    git("add", "records");
    git("commit", "-q", "-m", "records");
    git("update-ref", "refs/remotes/origin/ci/review-metrics", "HEAD");
  }
  const { GITHUB_STEP_SUMMARY: _summary, ...inherited } = process.env;
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src", script)], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    env: {
      ...inherited,
      PATH: `${dir}:${inherited.PATH ?? ""}`,
      GITHUB_WORKSPACE: dir,
      GITHUB_REPOSITORY: "owner/repo",
      GITHUB_RUN_ID: "1",
      GITHUB_OUTPUT: join(dir, "output.txt"),
      REVIEW_PR_NUMBER: "1",
      REVIEW_COMMIT_SHA: "0000000000000000000000000000000000000000",
      REVIEW_STEP_OUTCOME: "success",
      REVIEW_POSTED_OUTPUT: join(dir, "posted.json"),
      REVIEW_METRICS_OUTPUT: join(dir, "review-metrics.json"),
      ...env,
    },
  });
  const read = (name: string) => {
    try {
      return readFileSync(join(dir, name), "utf8");
    } catch {
      return "";
    }
  };
  return {
    output: read("output.txt"),
    record: read("review-metrics.json"),
    ghCalls: read("gh.log"),
    posted: join(dir, "posted.json"),
  };
}

describe("the review a `@claude review` comment asked for", () => {
  it("is recorded with the run", () => {
    const { record } = runScript("review-metrics.script.ts", {
      REVIEW_STRUCTURED_OUTPUT: verdict(),
      REVIEW_COMMENT: "@claude review quick security quality",
    });
    expect(JSON.parse(record)).toMatchObject({ review_depth: "quick", review_areas: ["security", "quality"] });
  });

  it("records as a standard review of the gated areas when no comment asked", () => {
    const { record } = runScript("review-metrics.script.ts", { REVIEW_STRUCTURED_OUTPUT: verdict() });
    expect(JSON.parse(record)).toMatchObject({ review_depth: "standard", review_areas: [] });
  });
});

describe("the reaction the poster hands to the comment", () => {
  it.each([
    ["no important finding", verdict(), "false", "reaction=rocket"],
    ["no important finding on a partial pass", verdict(), "true", "reaction=+1"],
    ["an important finding", verdict([IMPORTANT]), "false", "reaction=-1"],
    ["no verdict at all", "", "false", "reaction=confused"],
  ])("follows a round with %s", (_label, structuredOutput, partial, expected) => {
    const { output } = runScript("post-review.script.ts", {
      REVIEW_STRUCTURED_OUTPUT: structuredOutput,
      REVIEW_PARTIAL: partial,
    });
    expect(output).toContain(expected);
  });
});

describe("a partial pass's commit status", () => {
  it("is left to the full review when the pass reaches a verdict", () => {
    const { ghCalls } = runScript("post-review.script.ts", {
      REVIEW_STRUCTURED_OUTPUT: verdict(),
      REVIEW_PARTIAL: "true",
    });
    expect(ghCalls).not.toContain('"context":"claude-review"');
  });

  it("is left to the full review when the pass reaches no verdict", () => {
    const { ghCalls } = runScript("post-review.script.ts", {
      REVIEW_STRUCTURED_OUTPUT: "",
      REVIEW_PARTIAL: "true",
    });
    expect(ghCalls).not.toContain('"context":"claude-review"');
  });
});

describe("an earlier important a round left unresolved", () => {
  const open = { file: "src/a.ts", line: "10", description: "the old finding", status: "unresolved" };
  const round = (prior: object) =>
    JSON.stringify({ ...JSON.parse(verdict()), review_mode: "incremental", incremental_from_sha: "abcdef0", prior_importants: [prior] });

  it("posts the status as one important finding and lists it in the body", () => {
    const { ghCalls, output } = runScript("post-review.script.ts", { REVIEW_STRUCTURED_OUTPUT: round(open) });
    expect(ghCalls).toContain('"description":"1 important finding(s)"');
    expect(ghCalls).toContain("src/a.ts:10");
    expect(ghCalls).not.toContain("No issues found");
    expect(output).toContain("reaction=-1");
  });

  it("adds to a new important in the status", () => {
    const { ghCalls } = runScript("post-review.script.ts", {
      REVIEW_STRUCTURED_OUTPUT: JSON.stringify({ ...JSON.parse(round(open)), findings: [IMPORTANT] }),
    });
    expect(ghCalls).toContain('"description":"2 important finding(s)"');
  });

  it("leaves the count once a round marks it resolved", () => {
    const { ghCalls } = runScript("post-review.script.ts", {
      REVIEW_STRUCTURED_OUTPUT: round({ ...open, status: "resolved" }),
    });
    expect(ghCalls).toContain('"description":"no blocking issues"');
  });

  it("is carried into the record the next round reads", () => {
    const { record } = runScript("review-metrics.script.ts", { REVIEW_STRUCTURED_OUTPUT: round(open) });
    expect(JSON.parse(record).prior_importants).toEqual([open]);
  });
});

describe("an owner cut, across later rounds", () => {
  const cut = { file: "src/a.ts", line: "10", description: "cut to #400", status: "resolved", resolution: "cut" };
  // Composed, so no file holds a marker line a worker could not have written.
  const marker = (verb: string) => `review-${verb}: src/a.ts:10 #400`;
  const standing = [{ authorAssociation: "OWNER", includesCreatedEdit: false, body: marker("cut") }];
  const recorded = JSON.stringify({ pr_number: 1, timestamp: "1", prior_importants: [cut] }, null, 2);

  /** One round whose model returns no prior important, posted and then recorded. */
  function droppingRound(mode: "full" | "incremental", comments: object[], records: string[]) {
    const output = JSON.stringify({ ...JSON.parse(verdict()), review_mode: mode });
    const poster = runScript("post-review.script.ts", { REVIEW_STRUCTURED_OUTPUT: output }, comments, records);
    const { record } = runScript("review-metrics.script.ts", {
      REVIEW_STRUCTURED_OUTPUT: output,
      REVIEW_POSTED_INPUT: poster.posted,
    });
    return record;
  }

  it("holds over two rounds that drop it, the second one full", () => {
    const second = droppingRound("incremental", standing, [recorded]);
    expect(JSON.parse(second).prior_importants).toEqual([cut]);

    const third = droppingRound("full", standing, [second]);
    expect(JSON.parse(third).prior_importants).toEqual([cut]);
  });

  it("lapses once its comment is gone", () => {
    expect(JSON.parse(droppingRound("full", [], [recorded])).prior_importants).not.toContainEqual(cut);
  });

  it("counts an entry the model still calls cut after its comment is gone", () => {
    const output = JSON.stringify({ ...JSON.parse(verdict()), prior_importants: [cut] });
    const { ghCalls } = runScript("post-review.script.ts", { REVIEW_STRUCTURED_OUTPUT: output }, [], [recorded]);
    expect(ghCalls).toContain('"description":"1 important finding(s)"');
  });
});
