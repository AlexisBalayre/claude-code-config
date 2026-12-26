import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { findingId, findingMarker, fingerprint } from "@src/dislikes.utils";
import { dislikeRecordSchema } from "@src/review-metrics.schemas";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");
const WORKFLOW = readFileSync(resolve(PACKAGE_DIR, "../../.github/workflows/claude-review-dislikes.yml"), "utf8");
const LISTED = 'REVIEW_DISLIKE_LOGINS="Octo, hubot"';
const ID = findingId("a.ts", "The name misleads.");
const FP = fingerprint("a.ts", "docs/conventions/review.md#naming", "const changed = two;");
const BODY = `${findingMarker(ID, FP)}\nThe name misleads.`;
const NOT_FOUND = "gh: Not Found (HTTP 404)";

/** A review comment as the repository lists it, with the state of its PR and the 👎 it was given. */
interface Comment {
  state?: "OPEN" | "CLOSED" | "MERGED";
  by?: (string | null)[];
  editor?: string;
  body?: string;
  author?: string;
}

/** A finding as a run record of the PR holds it. */
const finding = (area = "quality", tag = "important", description = "The name misleads.") => ({
  file: "a.ts",
  description,
  area,
  tag,
});

/** A checkout whose metrics branch holds one record of PR 10 per list of findings. */
function workspace(records: (object[] | null)[]): string {
  const repo = mkdtempSync(join(tmpdir(), "metrics-"));
  const env = { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_SYSTEM: "/dev/null" };
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...args], { cwd: repo, env, stdio: "pipe" });
  git("init", "-q");
  mkdirSync(join(repo, "records"));
  records.forEach((findings, run) =>
    writeFileSync(join(repo, `records/${run}.json`), JSON.stringify({ pr_number: 10, findings }, null, 2)),
  );
  git("add", "-A");
  git("commit", "-q", "--allow-empty", "-m", "c");
  git("update-ref", "refs/remotes/origin/ci/review-metrics", "HEAD");
  return repo;
}

/**
 * Runs the script with `gh` stubbed: `profile` is the default branch's project.env, null when it
 * has none, and `stored` the comment ids already recorded. Calls are logged as `<arguments>`, a
 * PUT's body goes to `puts`, and calls matching `refuse` fail with `refusal`. With `lost`, a
 * PUT is committed and then fails. With `blind`, no file can be looked up once a PUT was sent.
 * With `twice`, the listing holds each comment twice. `records` are PR 10's on the metrics branch.
 */
function record({
  comments = [] as Comment[],
  profile = LISTED as string | null,
  stored = [] as number[],
  refuse = "",
  refusal = "gh: Server Error (HTTP 500)",
  refusals = 99,
  lost = false,
  blind = false,
  twice = false,
  records = [] as (object[] | null)[],
} = {}) {
  const dir = mkdtempSync(join(tmpdir(), "closed-pr-dislikes-"));
  const listed = comments.map(({ by = ["octo"], body = BODY, author = "github-actions[bot]" }, index) => ({
    node_id: `node${index}`,
    id: index + 1,
    pull_request_url: `https://api.github.com/repos/owner/repo/pulls/${index + 10}`,
    user: { login: author },
    body,
    reactions: { "-1": by.length },
  }));
  const nodes = Object.fromEntries(
    comments.map(({ state = "MERGED", by = ["octo"], editor, body = BODY }, index) => [
      `node${index}`,
      {
        editor: editor ? { login: editor } : null,
        body,
        path: "a.ts",
        url: `https://github.com/owner/repo/pull/${index + 10}#discussion_r${index + 1}`,
        pullRequest: { state, closedAt: state === "OPEN" ? null : "2026-02-01T00:00:00Z" },
        reactions: {
          nodes: by.map((login) => ({ createdAt: "2026-03-01T00:00:00Z", user: login ? { login } : null })),
        },
      },
    ]),
  );
  if (profile !== null) writeFileSync(join(dir, "profile"), `${profile}\n`);
  writeFileSync(join(dir, "comments"), JSON.stringify(twice ? [...listed, ...listed] : listed));
  writeFileSync(join(dir, "nodes"), JSON.stringify(nodes));
  for (const id of stored) writeFileSync(join(dir, `stored-${id}`), "");
  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh
dir="${dir}"
printf '%s\\n' "$*" >> "$dir/gh.log"
input=
case "$*" in *--input*) input=$(cat) ;; esac
if [ -n "$REFUSE" ] && printf '%s' "$*" | grep -qE -- "$REFUSE" && [ "$(grep -cE -- "$REFUSE" "$dir/gh.log")" -le "$REFUSALS" ]; then
  echo "$REFUSAL" >&2; exit 1
fi
case "$*" in
  *contents/.claude/project.env*)
    [ -f "$dir/profile" ] || { echo "${NOT_FOUND}" >&2; exit 1; }
    base64 < "$dir/profile" ;;
  *"-X PUT"*)
    printf '%s\\n' "$input" >> "$dir/puts"
    [ -z "$LOST" ] || { id=\${4##*dislikes/}; : > "$dir/stored-\${id%.json}"; echo "$REFUSAL" >&2; exit 1; } ;;
  *contents/dislikes/*)
    id=\${2##*dislikes/}; id=\${id%%.json*}
    if [ -n "$BLIND" ] && grep -q -- '-X PUT' "$dir/gh.log"; then echo "gh: Bad Gateway (HTTP 502)" >&2; exit 1; fi
    [ -f "$dir/stored-$id" ] || { echo "${NOT_FOUND}" >&2; exit 1; }
    echo sha ;;
  *pulls/comments\\?*)
    while [ "$1" != --jq ]; do shift; done
    jq -c "$2" "$dir/comments" ;;
  *"api graphql"*) printf '%s\\n' "$input" >> "$dir/queries"; printf '%s' "$input" | jq -c --slurpfile all "$dir/nodes" '{data: {nodes: [.variables.ids[] | $all[0][.]]}}' ;;
  *) exit 1 ;;
esac
`,
  );
  chmodSync(join(dir, "gh"), 0o755);
  const result = spawnSync(
    join(PACKAGE_DIR, "node_modules/.bin/tsx"),
    [join(PACKAGE_DIR, "src/record-dislikes.script.ts")],
    {
      cwd: PACKAGE_DIR,
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${dir}:${process.env.PATH ?? ""}`,
        GITHUB_REPOSITORY: "owner/repo",
        GITHUB_WORKSPACE: workspace(records),
        REFUSE: refuse,
        REFUSAL: refusal,
        REFUSALS: String(refusals),
        LOST: lost ? "1" : "",
        BLIND: blind ? "1" : "",
      },
    },
  );
  const lines = (name: string) =>
    existsSync(join(dir, name)) ? readFileSync(join(dir, name), "utf8").split("\n").filter(Boolean) : [];
  const calls = lines("gh.log");
  const puts = lines("puts").map((line) => {
    const { branch, content } = JSON.parse(line);
    return { branch, record: dislikeRecordSchema.parse(JSON.parse(Buffer.from(content, "base64").toString("utf8"))) };
  });
  return { status: result.status, stdout: result.stdout, stderr: result.stderr, calls, puts, queries: lines("queries") };
}

describe("the 👎 on closed pull requests", { timeout: 30_000 }, () => {
  it.each(["", null])("reads no comment and writes nothing with the key unset (profile %j)", (profile) => {
    const run = record({ profile, comments: [{}] });
    expect(run.status).toBe(0);
    expect(run.calls).toEqual(["api repos/owner/repo/contents/.claude/project.env --jq .content"]);
  });

  it("fails when the profile cannot be read", () => {
    const run = record({ comments: [{}], refuse: "project\\.env" });
    expect(run.status).not.toBe(0);
    expect(run.calls).toHaveLength(1);
  });

  it("records a listed login's 👎 on a merged or closed PR's finding", () => {
    const run = record({ comments: [{ state: "MERGED", by: ["OCTO", "stranger"] }, { state: "CLOSED" }] });
    expect(run.status).toBe(0);
    expect(run.puts.map(({ record }) => [record.pr_number, record.pr_state])).toEqual([
      [10, "MERGED"],
      [11, "CLOSED"],
    ]);
    expect(run.puts[0]).toMatchObject({
      branch: "ci/review-metrics",
      record: {
        repository: "owner/repo",
        pr_closed_at: "2026-02-01T00:00:00Z",
        comment_id: 1,
        comment_url: "https://github.com/owner/repo/pull/10#discussion_r1",
        file: "a.ts",
        finding_id: ID,
        fingerprint: FP,
        text: "The name misleads.",
        disliked_by: [{ login: "OCTO", at: "2026-03-01T00:00:00Z" }],
      },
    });
    expect(run.calls.filter((call) => call.includes("-X PUT"))[0]).toContain("contents/dislikes/1.json ");
  });

  it.each<[string, Comment]>([
    ["an unlisted login's", { by: ["stranger"] }],
    ["a deleted user's", { by: [null] }],
    ["one on an open PR", { state: "OPEN" }],
    ["one on a comment a person edited", { editor: "someone" }],
    ["one on an unmarked comment", { body: "The name misleads." }],
    ["one on a person's marked comment", { author: "someone" }],
  ])("writes nothing for %s 👎", (_case, comment) => {
    const run = record({ comments: [comment] });
    expect(run.status).toBe(0);
    expect(run.puts).toEqual([]);
  });

  it.each<[string, (object[] | null)[]]>([
    ["the important finding the comment marks", [[finding()]]],
    ["that finding, beside a failed run's record", [[finding()], null]],
    ["that finding, held by two rounds' records", [[finding()], [finding()]]],
    ["the important finding, not a nit worded the same", [[finding("perf", "nit"), finding()]]],
  ])("takes the area from %s", (_case, records) => {
    const run = record({ comments: [{}], records });
    expect(run.puts[0]!.record.area).toBe("quality");
    expect(run.stdout).not.toContain("::warning::");
  });

  it.each<[string, object[][]]>([
    ["no record of the PR", []],
    ["no finding worded as the comment's", [[finding("quality", "important", "Another defect.")]]],
    ["records that disagree", [[finding()], [finding("perf")]]],
    ["the description on another file", [[{ ...finding(), file: "b.ts" }]]],
  ])("records no area, and warns, with %s", (_case, records) => {
    const run = record({ comments: [{}], records });
    expect(run.status).toBe(0);
    expect(run.puts[0]!.record.area).toBeNull();
    expect(run.stdout).toContain("::warning::no reviewer area for comment 1");
  });

  it("leaves a file already there as it is", () => {
    const run = record({ comments: [{}, {}], stored: [1] });
    expect(run.puts.map(({ record }) => record.comment_id)).toEqual([2]);
    expect(run.calls).toContain("api repos/owner/repo/contents/dislikes/1.json?ref=ci/review-metrics --jq .sha");
  });

  it("fails, writing nothing, when the file cannot be looked up", () => {
    const run = record({ comments: [{}], refuse: "dislikes/1\\.json\\?ref" });
    expect(run.status).not.toBe(0);
    expect(run.puts).toEqual([]);
  });

  it("tries a refused write again", () => {
    const run = record({ comments: [{}], refuse: "-X PUT", refusal: "gh: Conflict (HTTP 409)", refusals: 1 });
    expect(run.status).toBe(0);
    expect(run.puts).toHaveLength(1);
  });

  it("fails with the write's error when it is refused every time, the lookups after it failing too", () => {
    const run = record({ comments: [{}], refuse: "-X PUT", refusal: "gh: Conflict (HTTP 409)", blind: true });
    expect(run.status).not.toBe(0);
    expect(run.calls.filter((call) => call.includes("-X PUT"))).toHaveLength(5);
    expect(run.stderr).toContain("HTTP 409");
    expect(run.stderr).not.toContain("HTTP 502");
  });

  it("records a comment the listing holds twice once", () => {
    const run = record({ comments: [{}], twice: true });
    expect(run.status).toBe(0);
    expect(run.puts).toHaveLength(1);
  });

  it("says so when it read only the newest comments", () => {
    // The stub serves the whole listing as every page, so one full page is a history past the bound.
    const run = record({ comments: Array.from({ length: 100 }, () => ({ body: "LGTM", by: [] })) });
    expect(run.status).toBe(0);
    expect(run.stdout).toContain("::warning::only the newest 3000 review comments were read");
  });

  it("takes a write whose response was lost as done", () => {
    const run = record({ comments: [{}, {}], lost: true });
    expect(run.status).toBe(0);
    expect(run.puts.map(({ record }) => record.comment_id)).toEqual([1, 2]);
  });

  it("asks GitHub for every field the record reads", () => {
    const { query } = JSON.parse(record({ comments: [{}] }).queries[0]!);
    for (const field of ["editor{login} body path url", "pullRequest{state closedAt}", "{createdAt user{login}}"]) {
      expect(query).toContain(field);
    }
  });

  it("records a finding that has no fingerprint", () => {
    const run = record({ comments: [{ body: `${findingMarker(ID, null)}\nThe name misleads.` }] });
    expect(run.status).toBe(0);
    expect(run.puts[0]!.record.fingerprint).toBeNull();
  });

  it("cuts the finding's text to 2000 characters", () => {
    const run = record({ comments: [{ body: `${findingMarker(ID, FP)}\n${"x".repeat(2001)}` }] });
    expect(run.puts[0]!.record.text).toBe("x".repeat(2000));
  });

  it("runs from the schedule or the default branch only", () => {
    expect(WORKFLOW).toContain(
      "\n    if: github.event_name == 'schedule' || github.ref_name == github.event.repository.default_branch\n",
    );
  });

  it("gives the token to the recording step alone", () => {
    expect(WORKFLOW.match(/GH_TOKEN|github\.token/g)).toHaveLength(2); // the one env line
    expect(WORKFLOW).toContain("persist-credentials: false");
    const steps = WORKFLOW.split(/^ {6}- /m).slice(1);
    expect(steps.filter((step) => step.includes("GH_TOKEN")).map((step) => step.split("\n")[0])).toEqual([
      "name: Record the 👎 on closed pull requests",
    ]);
  });
});
