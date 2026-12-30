import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { SUMMARY_MARKER, summaryBody } from "@src/summary-comment.utils";
import { verdictFile } from "../fixtures/verdict-file";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

const finding = (description: string) => ({
  file: "a.ts",
  line: "2",
  area: "correctness",
  confidence: "high",
  tag: "important",
  rule: null,
  description,
  body: null,
  suggestion: null as string | null,
});

const verdict = (findings: ReturnType<typeof finding>[]) =>
  JSON.stringify({
    reviewers_spawned: ["correctness"],
    reviewers_returned: ["correctness"],
    review_mode: "full",
    incremental_from_sha: null,
    prior_importants: [],
    findings,
    refuted_findings: [],
    process_issues: [],
  });

/**
 * Runs the poster with `gh` stubbed to log each call as `<arguments> <stdin>`, to list `comments`
 * (the bot's unless `by` says otherwise) through the call's own `--jq` filter as the pull request's,
 * and to refuse the calls that match `refuse`.
 */
function post(
  env: Record<string, string> = {},
  comments: { id: number; body: string; by?: string }[] = [],
  refuse = "",
  changed = "one\nchanged\n",
) {
  const dir = mkdtempSync(join(tmpdir(), "review-summary-"));
  const listed = comments.map(({ by, ...comment }) => ({ ...comment, user: { login: by ?? "github-actions[bot]" } }));
  writeFileSync(join(dir, "listed"), JSON.stringify(listed));
  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh
dir="${dir}"
input=
case "$*" in *--input*) input=$(cat) ;; esac
printf '%s %s\\n' "$*" "$input" >> "$dir/gh.log"
if [ -n "$REFUSE" ] && printf '%s %s' "$*" "$input" | grep -qE -- "$REFUSE"; then exit 1; fi
case "$*" in *--paginate*) ;; *) echo '{}'; exit ;; esac
while [ "$1" != --jq ]; do shift; done
jq -c "$2" "$dir/listed"
`,
  );
  chmodSync(join(dir, "gh"), 0o755);
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", ...args], {
      cwd: dir,
      encoding: "utf8",
    }).trim();
  const commit = (content: string) => {
    writeFileSync(join(dir, "a.ts"), content);
    git("add", "a.ts");
    git("commit", "-q", "-m", "a");
    return git("rev-parse", "HEAD");
  };
  git("init", "-q");
  const base = commit("one\ntwo\n");
  const head = commit(changed);
  const { GITHUB_STEP_SUMMARY: _summary, ...inherited } = process.env;
  const result = spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src/post-review.script.ts")], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    env: {
      ...inherited,
      PATH: `${dir}:${inherited.PATH ?? ""}`,
      GITHUB_WORKSPACE: dir,
      GITHUB_REPOSITORY: "owner/repo",
      GITHUB_RUN_ID: "1",
      REVIEW_PR_NUMBER: "1",
      REVIEW_COMMIT_SHA: head,
      REVIEW_MERGE_BASE: base,
      REVIEW_STEP_OUTCOME: "success",
      REVIEW_VERDICT_FILE: verdictFile(verdict([])),
      REVIEW_POSTED_OUTPUT: join(dir, "posted.json"),
      REFUSE: refuse,
      ...env,
    },
  });
  const calls = readFileSync(join(dir, "gh.log"), "utf8").split("\n").filter(Boolean);
  const payloads = (pattern: RegExp): { body: string; commit_id?: string; path?: string }[] =>
    calls.filter((call) => pattern.test(call)).map((call) => JSON.parse(call.slice(call.indexOf("--input - ") + 10)));
  const sent = (pattern: RegExp): string[] => payloads(pattern).map(({ body }) => body);
  return {
    status: result.status,
    head,
    calls,
    postedCount: JSON.parse(readFileSync(join(dir, "posted.json"), "utf8")).comments_posted as number,
    created: sent(/--method POST repos\/owner\/repo\/issues\/1\/comments /),
    edited: sent(/--method PATCH repos\/owner\/repo\/issues\/comments\/7 /),
    reviews: sent(/--method POST repos\/owner\/repo\/pulls\/1\/reviews /),
    reviewCommits: payloads(/--method POST repos\/owner\/repo\/pulls\/1\/reviews /).map(({ commit_id }) => commit_id),
    inline: payloads(/--method POST repos\/owner\/repo\/pulls\/1\/comments /),
  };
}

const record = (body: string) => JSON.parse(/^<!-- review-round:(.*) -->$/.exec(body.split("\n")[1])?.[1] ?? "null");

const earlier = {
  id: 7,
  body: [
    SUMMARY_MARKER,
    '<!-- review-round:{"sha":"abc","round":1,"at":"2026-10-29T10:00:00Z"} -->',
    "## Claude code review",
    "",
    "<!-- full-pass -->",
    "the last full verdict",
    "<!-- /full-pass -->",
  ].join("\n"),
};

describe("the review's one summary comment", () => {
  it("is created by the first round, and a clean round posts no review", () => {
    const run = post();
    expect(run.created).toHaveLength(1);
    expect(run.reviews).toEqual([]);
    expect(run.created[0].startsWith(`${SUMMARY_MARKER}\n`)).toBe(true);
    expect(run.created[0]).toContain("No issues found.");
    expect(record(run.created[0])).toMatchObject({ sha: run.head, round: 1 });
    expect(run.calls.join("\n")).toContain('"state":"success"');
  });

  it("is edited by a later round", () => {
    const run = post({}, [earlier]);
    expect(run.created).toEqual([]);
    expect(run.edited).toHaveLength(1);
    expect(record(run.edited[0]).round).toBe(2);
    expect(run.edited[0]).not.toContain("the last full verdict");
  });

  it("edits the newest of the bot's summary comments", () => {
    const newer = { id: 7, body: earlier.body.replace('"round":1', '"round":3') };
    const run = post({}, [{ ...earlier, id: 5 }, newer]);
    expect(record(run.edited[0]).round).toBe(4);
  });

  it("leaves alone a summary comment someone else wrote", () => {
    const run = post({}, [{ ...earlier, by: "someone" }]);
    expect(run.edited).toEqual([]);
    expect(record(run.created[0]).round).toBe(1);
  });

  it("keeps a full verdict it wrote itself through a partial pass", () => {
    const run = post({ REVIEW_PARTIAL: "true" }, [{ id: 7, body: post().created[0] }]);
    expect(run.edited[0]).toMatch(/<!-- full-pass -->\nNo issues found\.[\s\S]*<!-- \/full-pass -->/);
  });

  // The crate's tests read the same file, so the poster and `ready-check` cannot drift apart.
  it("writes the record ready-check reads", () => {
    const body = summaryBody(null, {
      heading: "## Claude code review",
      lines: ["No issues found."],
      runUrl: "https://example.test/run",
      sha: "abcdef1234567890abcdef1234567890abcdef12",
      at: new Date("2026-10-29T10:00:00.500Z"),
      notFull: null,
    });
    const fixture = resolve(PACKAGE_DIR, "test/fixtures/summary-comment.txt");
    expect(`${body}\n`).toBe(readFileSync(fixture, "utf8"));
  });

  it("keeps the last full verdict through a partial pass", () => {
    const run = post({ REVIEW_PARTIAL: "true" }, [earlier]);
    expect(run.edited[0]).toContain("### Latest pass (partial)");
    expect(run.edited[0]).toContain("<!-- full-pass -->\nthe last full verdict\n<!-- /full-pass -->");
    expect(record(run.edited[0]).round).toBe(2);
  });

  it("keeps the last full verdict through a round with no verdict", () => {
    const run = post({ REVIEW_STEP_OUTCOME: "failure" }, [earlier]);
    expect(run.edited[0]).toContain("### Latest pass (no verdict)");
    expect(run.edited[0]).toContain("<!-- full-pass -->\nthe last full verdict\n<!-- /full-pass -->");
    expect(record(run.edited[0]).round).toBe(2);
  });

  it.each(["partial", "no verdict"] as const)("copies no counted line through a %s round", (notFull) => {
    const counted = '<!-- review-counted:{"sha":"abc","ids":["a1"],"at":"2026-10-29T10:00:00Z"} -->';
    const previous = earlier.body.replace("<!-- /full-pass -->", `${counted}\n<!-- /full-pass -->`);
    const body = summaryBody(previous, {
      heading: "## Claude code review",
      lines: ["Nothing to add."],
      runUrl: "https://example.test/run",
      sha: "abcdef1234567890abcdef1234567890abcdef12",
      at: new Date("2026-10-29T11:00:00Z"),
      notFull,
    });
    expect(body).toContain("<!-- full-pass -->\nthe last full verdict\n<!-- /full-pass -->");
    expect(body).not.toContain("review-counted");
  });

  it("lists only the finding GitHub refused, and counts the comments it took", () => {
    const run = post(
      { REVIEW_VERDICT_FILE: verdictFile(verdict([finding("breaks"), finding("leaks")])) },
      [],
      "pulls/1/comments .*leaks",
    );
    const [onDiff, unanchored] = run.created[0].split("with no line in this diff to anchor to");
    expect(onDiff).toContain("1 important finding on the diff");
    expect(unanchored).toContain("leaks");
    expect(unanchored).not.toContain("breaks");
    expect(run.postedCount).toBe(1);
  });

  it("posts each important as its own inline comment on the reviewed commit, with no review", () => {
    const run = post({ REVIEW_VERDICT_FILE: verdictFile(verdict([finding("breaks"), finding("leaks")])) });
    expect(run.inline).toMatchObject([
      { path: "a.ts", commit_id: run.head, body: expect.stringContaining("breaks") },
      { path: "a.ts", commit_id: run.head, body: expect.stringContaining("leaks") },
    ]);
    expect(run.reviews).toEqual([]);
    expect(run.created[0]).toContain("2 important findings on the diff.");
    expect(run.calls.join("\n")).toContain('"description":"2 important finding(s)"');
  });

  it("names no commit on a review when the run has no sha", () => {
    const run = post({ REVIEW_COMMIT_SHA: "" }, [], "--method POST repos/owner/repo/issues/1/comments");
    expect(run.reviewCommits).toEqual([undefined]);
  });

  it("comments on the checked-out commit when the run has no sha", () => {
    const run = post({ REVIEW_COMMIT_SHA: "", REVIEW_VERDICT_FILE: verdictFile(verdict([finding("breaks")])) });
    expect(run.inline).toMatchObject([{ path: "a.ts", commit_id: run.head }]);
  });

  it("comments on the run's sha when the checkout is on another commit", () => {
    const sha = "0".repeat(40);
    const run = post({ REVIEW_COMMIT_SHA: sha, REVIEW_VERDICT_FILE: verdictFile(verdict([finding("breaks")])) });
    expect(run.inline).toMatchObject([{ path: "a.ts", commit_id: sha }]);
  });

  it("spans a finding's added line range with a committable suggestion", () => {
    const ranged = { ...finding("breaks"), line: "1-2", suggestion: "fixed" };
    const partial = { ...finding("leaks"), line: "2-3", suggestion: "fixed" };
    const single = { ...finding("drops"), line: "1" };
    const run = post({ REVIEW_VERDICT_FILE: verdictFile(verdict([ranged, partial, single])) }, [], "", "uno\ndos\n");
    expect(run.inline).toMatchObject([
      { start_line: 1, start_side: "RIGHT", line: 2, side: "RIGHT", body: expect.stringContaining("```suggestion\n") },
      { line: 2, body: expect.stringContaining("```\nfixed\n```") },
      { line: 1 },
    ]);
    expect(run.inline[1].body).not.toContain("```suggestion");
    expect(run.inline[1]).not.toHaveProperty("start_line");
    expect(run.inline[2]).not.toHaveProperty("start_line");
  });

  it("lists a finding whose inline comment GitHub refused", () => {
    const run = post({ REVIEW_VERDICT_FILE: verdictFile(verdict([finding("breaks")])) }, [], "pulls/1/comments");
    expect(run.created[0]).toContain("with no line in this diff to anchor to");
    expect(run.created[0]).toContain("breaks");
  });

  it("lets no finding close the region a later partial pass reads", () => {
    const quoted = finding("prints <!-- /full-pass --> early");
    const run = post({ REVIEW_VERDICT_FILE: verdictFile(verdict([{ ...quoted, file: "gone.ts" }])) });
    expect(run.created[0].split("<!-- /full-pass -->")).toHaveLength(2);
  });

  it("is posted anew when the edit is refused", () => {
    const run = post({}, [earlier], "--method PATCH");
    expect(run.created).toHaveLength(1);
    expect(record(run.created[0]).round).toBe(2);
    expect(run.reviews).toEqual([]);
  });

  it.each([
    ["the comments cannot be listed", "--paginate"],
    ["the comment cannot be written", "--method POST repos/owner/repo/issues/1/comments"],
  ])("gives way to a review with the whole verdict when %s", (_label, refuse) => {
    const run = post({}, [], refuse);
    expect(run.reviews).toHaveLength(1);
    expect(run.reviews[0].startsWith("## Claude code review\n")).toBe(true);
    expect(run.reviews[0]).toContain("No issues found.");
    // `ready-check` reads this review's commit as the round's reviewed head.
    expect(run.reviewCommits).toEqual([run.head]);
    expect(run.status).toBe(0);
  });

  it("fails the head when neither the comment nor a review can be posted", () => {
    const run = post({}, [], "--method POST repos/owner/repo/(issues|pulls)/");
    expect(run.calls.join("\n")).toContain('"description":"the review could not be posted"');
    expect(run.status).not.toBe(0);
  });
});
