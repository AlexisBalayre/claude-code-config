import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { countedLine, findingId, findingMarker, fingerprint } from "@src/dislikes.utils";
import { dislikeLogins } from "@src/opt-ins.utils";
import { verdictFile } from "../fixtures/verdict-file";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");
const LISTED = 'REVIEW_DISLIKE_LOGINS="Octo, hubot" # who may rule';

const finding = (description: string, rule: string | null = "docs/conventions/review.md#naming") => ({
  file: "a.ts",
  line: "2",
  area: "correctness",
  confidence: "high",
  tag: "important",
  rule,
  description,
  body: null as string | null,
  suggestion: null,
});

const carried = (description: string) => ({ file: "a.ts", line: "2", description, status: "unresolved" });

const refutation = (description: string) => ({
  file: "a.ts",
  line: "2",
  area: "correctness",
  confidence: "high",
  tag: "important",
  description,
  refutation: "The line above guards it.",
});

const verdict = (
  findings: ReturnType<typeof finding>[],
  priors: ReturnType<typeof carried>[] = [],
  refuted: ReturnType<typeof refutation>[] = [],
) =>
  JSON.stringify({
    reviewers_spawned: ["correctness"],
    reviewers_returned: ["correctness"],
    review_mode: "full",
    incremental_from_sha: null,
    prior_importants: priors,
    findings,
    refuted_findings: refuted,
    process_issues: [],
  });

/** An inline comment as the pull request lists it, with the 👎 it was given. */
interface Disliked {
  body: string;
  by?: string[];
  editor?: string;
  author?: string;
  pr?: number;
}

/**
 * Runs the poster with `gh` stubbed: `profile` is the default branch's project.env and `disliked`
 * the repository's review comments. Calls are logged as `<arguments> <stdin>`, and those that
 * match `refuse` fail. The reviewed commit leaves `content` in `a.ts`.
 */
function post({
  findings = [] as ReturnType<typeof finding>[],
  priors = [] as ReturnType<typeof carried>[],
  refuted = [] as ReturnType<typeof refutation>[],
  profile = LISTED,
  disliked = [] as Disliked[],
  refuse = "",
  content = "one\nconst changed = two;\n",
  conversation = [] as string[],
  env = {} as Record<string, string>,
} = {}) {
  const dir = mkdtempSync(join(tmpdir(), "review-dislikes-"));
  const comments = disliked.map(({ body, by = ["octo"], author = "github-actions[bot]", pr = 1 }, index) => ({
    node_id: `node${index}`,
    id: index + 1,
    pull_request_url: `https://api.github.com/repos/owner/repo/pulls/${pr}`,
    path: "a.ts",
    html_url: `https://github.com/owner/repo/pull/${pr}#discussion_r${index + 1}`,
    user: { login: author },
    body,
    reactions: { "-1": by.length },
  }));
  const reactors = Object.fromEntries(
    disliked.map(({ by = ["octo"], editor }, index) => [
      `node${index}`,
      {
        editor: editor ? { login: editor } : null,
        body: "",
        path: "a.ts",
        url: "",
        pullRequest: { state: "OPEN", closedAt: null },
        reactions: { nodes: by.map((login) => ({ createdAt: "2026-01-01T00:00:00Z", user: { login } })) },
      },
    ]),
  );
  writeFileSync(join(dir, "profile"), `${profile}\n`);
  writeFileSync(join(dir, "comments"), JSON.stringify(comments));
  writeFileSync(join(dir, "reactors"), JSON.stringify(reactors));
  writeFileSync(
    join(dir, "conversation"),
    JSON.stringify({ comments: conversation.map((body) => ({ authorAssociation: "NONE", includesCreatedEdit: false, body })) }),
  );
  writeFileSync(
    join(dir, "gh"),
    `#!/bin/sh
dir="${dir}"
input=
case "$*" in *--input*) input=$(cat) ;; esac
printf '%s %s\\n' "$*" "$input" >> "$dir/gh.log"
if [ -n "$REFUSE" ] && printf '%s %s' "$*" "$input" | grep -qE -- "$REFUSE"; then exit 1; fi
case "$*" in
  *contents/.claude/project.env*) base64 < "$dir/profile" ;;
  *pulls/comments\\?*)
    page=1 size=30 order=.
    case "$2" in *'&page='*) page=\${2##*&page=} ;; esac
    case "$2" in *per_page=*) size=\${2##*per_page=}; size=\${size%%&*} ;; esac
    case "$2" in *'sort=created&direction=desc'*) order='sort_by(-.id)' ;; esac
    while [ "$1" != --jq ]; do shift; done
    jq -c "$order | .[($page - 1) * $size:$page * $size] | $2" "$dir/comments" ;;
  *pulls/1/comments\\?*)
    case "$*" in *--paginate*) slice=. ;; *) slice='.[:100]' ;; esac
    while [ "$1" != --jq ]; do shift; done
    jq -c 'map(select(.pull_request_url | endswith("/1"))) | '"$slice | $2" "$dir/comments" ;;
  *"pr view"*comments*) cat "$dir/conversation" ;;
  *"api graphql"*) printf '%s' "$input" | jq -c --slurpfile all "$dir/reactors" '{data: {nodes: [.variables.ids[] | $all[0][.]]}}' ;;
  *--paginate*) ;;
  *) echo '{}' ;;
esac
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
  const head = commit(content);
  const { GITHUB_STEP_SUMMARY: _summary, ...inherited } = process.env;
  const scriptEnv = {
    ...inherited,
    PATH: `${dir}:${inherited.PATH ?? ""}`,
    GITHUB_WORKSPACE: dir,
    GITHUB_REPOSITORY: "owner/repo",
    GITHUB_RUN_ID: "1",
    REVIEW_PR_NUMBER: "1",
    REVIEW_COMMIT_SHA: head,
    REVIEW_MERGE_BASE: base,
    REVIEW_STEP_OUTCOME: "success",
    REVIEW_VERDICT_FILE: verdictFile(verdict(findings, priors, refuted)),
    REVIEW_POSTED_OUTPUT: join(dir, "posted.json"),
    REVIEW_POSTED_INPUT: join(dir, "posted.json"),
    REVIEW_METRICS_OUTPUT: join(dir, "record.json"),
    REFUSE: refuse,
    ...env,
  };
  const runScript = (script: string) =>
    spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src", script)], {
      cwd: PACKAGE_DIR,
      encoding: "utf8",
      env: scriptEnv,
    });
  const result = runScript("post-review.script.ts");
  const calls = readFileSync(join(dir, "gh.log"), "utf8").split("\n").filter(Boolean);
  const sent = (pattern: RegExp) =>
    calls.filter((call) => pattern.test(call)).map((call) => JSON.parse(call.slice(call.indexOf("--input - ") + 10)));
  const summary: string = sent(/--method POST repos\/owner\/repo\/issues\/1\/comments /)[0].body;
  return {
    status: result.status,
    head,
    calls,
    summary,
    inline: sent(/--method POST repos\/owner\/repo\/pulls\/1\/reviews /).flatMap((review) =>
      review.comments.map((comment: { body: string }) => comment.body),
    ) as string[],
    verdict: sent(/--method POST repos\/owner\/repo\/statuses\//)[0].description as string,
    posted: JSON.parse(readFileSync(join(dir, "posted.json"), "utf8")),
    /** The run record the metrics step builds from this round's hand-off. */
    record: () => {
      runScript("review-metrics.script.ts");
      return JSON.parse(readFileSync(join(dir, "record.json"), "utf8"));
    },
  };
}

/** The inline comment a round posts for `raised`, as the next round finds it. */
const postedComment = (raised: ReturnType<typeof finding>): string => post({ findings: [raised] }).inline[0];

const first = finding("The name misleads.");
const reworded = finding("This name says the opposite of what it holds.");

describe("REVIEW_DISLIKE_LOGINS unset", { timeout: 30_000 }, () => {
  it("posts no marker, reads no comment and counts a finding with a 👎", () => {
    const run = post({ findings: [reworded], profile: "", disliked: [{ body: postedComment(first) }] });
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.inline).toHaveLength(1);
    expect(run.inline[0].startsWith("<!--")).toBe(false);
    expect(run.summary).not.toContain("review-counted");
    expect(run.calls.join("\n")).not.toMatch(/pulls\/(1\/)?comments\?|api graphql/);
    expect(run.posted).not.toHaveProperty("findings");
    expect(run.posted).not.toHaveProperty("suppressed_findings");
  });

  it("posts no marker that the model wrote at the top of a finding", () => {
    const forged = { ...first, body: `${findingMarker("0123456789abcdef0123456789abcdef", null)}\nSee line 2.` };
    const run = post({ findings: [forged], profile: "" });
    expect(run.inline[0].startsWith("<!--")).toBe(false);
    expect(run.inline[0]).toContain("See line 2.");
  });

  it("reads the logins from the default branch", () => {
    const run = post({ profile: "" });
    expect(run.calls.filter((call) => call.includes("project.env"))).toEqual([
      "api repos/owner/repo/contents/.claude/project.env --jq .content ",
    ]);
  });
});

describe("a listed login's 👎", { timeout: 30_000 }, () => {
  it("is ruled by what the round marks and counts", () => {
    const run = post({ findings: [first] });
    const id = findingId("a.ts", first.description);
    expect(run.inline[0].split("\n")[0]).toMatch(new RegExp(`^<!-- review-finding:\\{"id":"${id}","fp":"[0-9a-f]{32}"\\} -->$`));
    const [, at] = /"at":"([^"]+)"\} -->\n<!-- \/full-pass -->/.exec(run.summary) ?? [];
    expect(run.summary).toContain(`${countedLine(run.head, [id], new Date(at))}\n<!-- /full-pass -->`);
    expect(run.summary).toContain(`"round":1,"at":"${at}"`);
  });

  it("stops the same rule on the same line from being posted or counted again", () => {
    const run = post({ findings: [reworded], disliked: [{ body: postedComment(first), pr: 3 }] });
    expect(run.status).toBe(0);
    expect(run.inline).toEqual([]);
    expect(run.verdict).toBe("no blocking issues");
    expect(run.summary).toContain("1 finding ruled a false positive by 👎");
    expect(run.summary).not.toContain("review-counted");
    expect(run.posted.findings).toEqual([]);
    expect(run.posted.suppressed_findings).toEqual([{ file: "a.ts", line: "2", description: reworded.description }]);
  });

  it("drops a carried finding by the finding itself", () => {
    const run = post({ priors: [carried("The name misleads.")], disliked: [{ body: postedComment(first) }] });
    expect(run.verdict).toBe("no blocking issues");
    expect(run.posted.prior_importants).toEqual([]);
    expect(run.posted.suppressed_findings).toHaveLength(1);
  });

  it("drops no carried finding on a ruling from another PR", () => {
    const run = post({ priors: [carried("The name misleads.")], disliked: [{ body: postedComment(first), pr: 3 }] });
    expect(run.verdict).toBe("1 important finding(s)");
  });

  it.each([
    ["no 👎", { by: [] }],
    ["a 👎 of a login that is not listed", { by: ["mallory"] }],
    ["a 👎 but someone else's edit", { editor: "mallory" }],
  ])("keeps a carried finding while another comment of it on this PR has %s", (_case, how) => {
    const body = postedComment(first);
    for (const disliked of [[{ body }, { body, ...how }], [{ body, ...how }, { body }]]) {
      const run = post({ priors: [carried("The name misleads.")], disliked });
      expect(run.verdict).toBe("1 important finding(s)");
      expect(run.posted).not.toHaveProperty("suppressed_findings");
    }
  });

  it("drops a carried finding whose unruled comment is on another PR", () => {
    const body = postedComment(first);
    const run = post({ priors: [carried("The name misleads.")], disliked: [{ body }, { body, by: [], pr: 3 }] });
    expect(run.verdict).toBe("no blocking issues");
  });

  it("gives no fingerprint to a comment moved off the finding's line", () => {
    const moved = { ...reworded, line: "1" };
    const run = post({ findings: [moved], disliked: [{ body: postedComment(first), pr: 3 }] });
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.inline[0].split("\n")[0]).not.toContain('"fp"');
  });

  it("keeps a carried finding that was not ruled", () => {
    const run = post({ priors: [carried("Another defect.")], disliked: [{ body: postedComment(first) }] });
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.posted).not.toHaveProperty("suppressed_findings");
  });

  it("counts a carried finding's id beside the status count", () => {
    const run = post({ priors: [carried("The name misleads.")] });
    expect(run.verdict).toBe("1 important finding(s)");
    const id = findingId("a.ts", "The name misleads.");
    expect(run.summary).toContain(`<!-- review-counted:{"sha":"${run.head}","ids":["${id}"],"at":"`);
  });

  it.each([
    ["another rule on the same line", { findings: [finding(reworded.description, "docs/conventions/review.md#other")] }],
    ["the same rule on a line that now reads otherwise", { findings: [reworded], content: "one\nconst other = two;\n" }],
  ])("still counts %s", (_case, round) => {
    const run = post({ ...round, disliked: [{ body: postedComment(first) }] });
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.inline).toHaveLength(1);
  });

  it("fingerprints no line the head holds twice", () => {
    const content = "one\nconst changed = two;\nif (other) {\n  const changed = two;\n}\n";
    const run = post({ findings: [reworded], content, disliked: [{ body: postedComment(first) }] });
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.inline[0].split("\n")[0]).not.toContain('"fp"');
  });

  it("fingerprints a short line the head holds once", () => {
    const run = post({ findings: [first], content: "one\nreturn null;\n" });
    expect(run.inline[0].split("\n")[0]).toContain('"fp"');
  });

  it("gives two findings that read alike an id each, so a 👎 on one comment rules one", () => {
    const run = post({ findings: [first, { ...first, line: "" }] });
    const second = `${first.description} (2)`;
    const ids = [findingId("a.ts", first.description), findingId("a.ts", second)];
    expect(run.inline).toHaveLength(1);
    expect(run.inline[0]).toContain(ids[0]);
    expect(run.summary).toContain(`"ids":${JSON.stringify(ids)}`);
    expect(run.posted.findings).toMatchObject([{ description: first.description }, { description: second }]);
  });

  it("records the description it gave a finding, which the next round carries", () => {
    const run = post({ findings: [first, { ...first, line: "" }] });
    expect(run.record().findings).toMatchObject([{ description: first.description }, { description: `${first.description} (2)` }]);
  });

  it("gives no new finding the id a comment of this PR holds", () => {
    const later = { ...first, line: "" };
    const here = post({ findings: [later], disliked: [{ body: postedComment(first) }] });
    expect(here.summary).toContain(`"ids":["${findingId("a.ts", `${first.description} (2)`)}"]`);
    const elsewhere = post({ findings: [later], disliked: [{ body: postedComment(first), pr: 3 }] });
    expect(elsewhere.summary).toContain(`"ids":["${findingId("a.ts", first.description)}"]`);
  });

  it("drops the carried finding that was ruled and keeps a new one that reads alike", () => {
    const run = post({
      findings: [{ ...first, line: "" }],
      priors: [carried(first.description)],
      disliked: [{ body: postedComment(first) }],
    });
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.posted.prior_importants).toEqual([]);
    expect(run.posted.findings).toMatchObject([{ description: `${first.description} (2)` }]);
  });

  // `ready-check` takes off every counted entry of a ruled id, so none may share one with a comment.
  const ruledId = findingId("a.ts", first.description);
  const countedIds = (summary: string) => JSON.parse(/"ids":(\[[^\]]*\])/.exec(summary)?.[1] ?? "[]") as string[];

  it("counts a new finding with no comment under an id of its own beside a ruled comment", () => {
    const run = post({ findings: [{ ...first, line: "" }], disliked: [{ body: postedComment(first) }] });
    expect(countedIds(run.summary)).toEqual([findingId("a.ts", `${first.description} (2)`)]);
  });

  it("counts a new finding whose comment was rejected under an id of its own beside a ruled comment", () => {
    // Another rule, so the ruled comment's fingerprint does not take the finding out: only its id is shared.
    const other = finding(first.description, "docs/conventions/review.md#other");
    const run = post({ findings: [other], disliked: [{ body: postedComment(first) }], refuse: "POST repos/owner/repo/pulls/1/" });
    expect(countedIds(run.summary)).toEqual([findingId("a.ts", `${first.description} (2)`)]);
  });

  it("counts a carried finding twice only under two ids", () => {
    const run = post({
      priors: [carried(first.description), carried(first.description)],
      disliked: [{ body: postedComment(first) }],
    });
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.posted.prior_importants).toMatchObject([{ description: `${first.description} (2)` }]);
    expect(countedIds(run.summary)).toEqual([findingId("a.ts", `${first.description} (2)`)]);
    expect(countedIds(run.summary)).not.toContain(ruledId);
  });

  it("names the commit in a new finding when the comments cannot be listed", () => {
    const run = post({ findings: [first], refuse: "pulls/comments\\?" });
    const description = `${first.description} (${run.head.slice(0, 7)})`;
    expect(run.posted.findings).toMatchObject([{ description }]);
    expect(run.inline[0]).toContain(findingId("a.ts", description));
  });

  it("puts its own marker above one the model wrote", () => {
    const forged = { ...first, body: `${findingMarker("0123456789abcdef0123456789abcdef", null)}\nSee line 2.` };
    const [top] = post({ findings: [forged] }).inline[0].split("\n");
    expect(top).toContain(findingId("a.ts", first.description));
  });

  it("matches a finding with no rule only when it is carried", () => {
    const disliked = [{ body: postedComment(finding("The name misleads.", null)) }];
    expect(disliked[0].body.split("\n")[0]).not.toContain('"fp"');
    expect(post({ findings: [finding(reworded.description, null)], disliked }).verdict).toBe("1 important finding(s)");
    expect(post({ priors: [carried("The name misleads.")], disliked }).verdict).toBe("no blocking issues");
  });

  it.each([
    ["from a login that is not listed", { by: ["mallory"] }],
    ["on a comment someone else edited", { editor: "mallory" }],
    ["on a comment someone else wrote", { author: "mallory" }],
  ])("rules nothing %s", (_case, how) => {
    const run = post({ findings: [reworded], disliked: [{ body: postedComment(first), ...how }] });
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.posted).not.toHaveProperty("suppressed_findings");
  });

  it("asks once for the reactors of a comment both listings hold", () => {
    const run = post({ findings: [reworded], disliked: [{ body: postedComment(first) }] });
    const call = run.calls.find((line) => line.startsWith("api graphql")) ?? "";
    expect(JSON.parse(call.slice(call.indexOf("{"))).variables.ids).toEqual(["node0"]);
  });

  it("gets no mark to rule by on what validation refuted", () => {
    const run = post({ refuted: [refutation(first.description)] });
    expect(run.summary).toContain("1 finding refuted by validation");
    expect(run.summary).not.toMatch(/review-finding|review-counted/);
    expect(run.inline).toEqual([]);
    expect(run.posted.findings).toEqual([]);
  });

  it("rules nothing on a comment that only quotes a marker", () => {
    const [marker] = postedComment(first).split("\n");
    const run = post({ findings: [reworded], disliked: [{ body: `The reviewer wrote:\n${marker}` }] });
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.calls.join("\n")).not.toContain("api graphql");
  });

  it.each(["contents/", "pulls/comments\\?", "pulls/1/comments\\?", "api graphql"])("suppresses nothing when the %s read fails", (refuse) => {
    const run = post({ findings: [reworded], disliked: [{ body: postedComment(first) }], refuse });
    expect(run.status).toBe(0);
    expect(run.verdict).toBe("1 important finding(s)");
    expect(run.inline).toHaveLength(1);
    expect(run.summary).not.toContain("👎 rulings were read from the newest 3000 review comments");
  });
});

describe("a history longer than the bound", { timeout: 60_000 }, () => {
  /** `count` unmarked comments of another PR. */
  const unmarked = (count: number): Disliked[] => Array.from({ length: count }, () => ({ body: "LGTM", by: [], pr: 2 }));
  const listings = (calls: string[]) => calls.filter((call) => call.includes("repos/owner/repo/pulls/comments?"));
  const notice = "👎 rulings were read from the newest 3000 review comments";

  it("stops after 30 pages, says so, and reads no older 👎 of another PR", () => {
    const run = post({ findings: [reworded], disliked: [{ body: postedComment(first), pr: 3 }, ...unmarked(3000)] });
    expect(listings(run.calls)).toHaveLength(30);
    expect(listings(run.calls).join("\n")).not.toContain("--paginate");
    expect(run.summary).toContain(notice);
    expect(run.verdict).toBe("1 important finding(s)");
  });

  it("rules by the PR's own comment older than the bound", () => {
    const disliked = [{ body: postedComment(first) }, ...unmarked(3000)];
    const run = post({ priors: [carried(first.description)], disliked });
    expect(run.verdict).toBe("no blocking issues");
  });

  it("keeps the id of the PR's own comment older than the bound", () => {
    const disliked = [{ body: postedComment(first), by: [] }, ...unmarked(3000)];
    const run = post({ findings: [first], disliked });
    expect(run.posted.findings).toMatchObject([{ description: `${first.description} (2)` }]);
  });

  it("rules by another PR's comment on the last page read", () => {
    const run = post({ findings: [reworded], disliked: [{ body: postedComment(first), pr: 3 }, ...unmarked(2999)] });
    expect(run.verdict).toBe("no blocking issues");
  });

  it("reads every page of the PR's own comments", () => {
    const own = Array.from({ length: 100 }, () => ({ body: "LGTM", by: [] }));
    const disliked = [...own, { body: postedComment(first) }, ...unmarked(3000)];
    const run = post({ priors: [carried(first.description)], disliked });
    expect(run.verdict).toBe("no blocking issues");
  });

  it("rules by another PR's comment among the newest", () => {
    const run = post({ findings: [reworded], disliked: [...unmarked(3000), { body: postedComment(first), pr: 3 }] });
    expect(run.verdict).toBe("no blocking issues");
    expect(run.summary).toContain(notice);
  });

  it("reads a short history in one page and says nothing", () => {
    const run = post({ findings: [reworded], disliked: [{ body: postedComment(first), pr: 3 }] });
    expect(listings(run.calls)).toHaveLength(1);
    expect(run.summary).not.toContain(notice);
  });
});

describe("a conversation past the default output buffer", { timeout: 30_000 }, () => {
  it("still reopens a finding the model calls overruled with no owner marker", () => {
    const overruled = { ...carried(first.description), status: "resolved", resolution: "overruled" };
    const run = post({ priors: [overruled], conversation: ["x".repeat(2_000_000)] });
    expect(run.verdict).toBe("1 important finding(s)");
  });
});

describe("the hidden lines", () => {
  // `ready-check`'s tests use these same shapes.
  it("are written as ready-check reads them", () => {
    expect(findingMarker("0123456789abcdef0123456789abcdef", "fedcba9876543210fedcba9876543210")).toBe(
      '<!-- review-finding:{"id":"0123456789abcdef0123456789abcdef","fp":"fedcba9876543210fedcba9876543210"} -->',
    );
    expect(findingMarker("0123456789abcdef0123456789abcdef", null)).toBe('<!-- review-finding:{"id":"0123456789abcdef0123456789abcdef"} -->');
    expect(countedLine("abc", ["0123456789abcdef0123456789abcdef"], new Date("2026-10-29T10:00:00.123Z"))).toBe(
      '<!-- review-counted:{"sha":"abc","ids":["0123456789abcdef0123456789abcdef"],"at":"2026-10-29T10:00:00Z"} -->',
    );
  });

  it("fingerprint a finding by its file, its rule and the line's trimmed text", () => {
    const fp = fingerprint("a.ts", "rule", "const a = b;");
    expect(fp).toMatch(/^[0-9a-f]{32}$/);
    expect(fingerprint("a.ts", "rule", "  const a = b;\t")).toBe(fp);
    expect(fingerprint("b.ts", "rule", "const a = b;")).not.toBe(fp);
    expect(fingerprint("a.ts", "other", "const a = b;")).not.toBe(fp);
    expect(fingerprint("a.ts", "rule", "const a = c;")).not.toBe(fp);
    expect(fingerprint("a.ts", null, "const a = b;")).toBeNull();
  });

  it.each(["", "   "])("fingerprint no blank line, such as %j", (line) => {
    expect(fingerprint("a.ts", "rule", line)).toBeNull();
  });

  it("list the logins split on spaces and commas, lowercased, without the comment", () => {
    expect(dislikeLogins(LISTED)).toEqual(["octo", "hubot"]);
    expect(dislikeLogins('REVIEW_DISLIKE_LOGINS="@Octo, @hubot"')).toEqual(["octo", "hubot"]);
    expect(dislikeLogins('REVIEW_DISLIKE_LOGINS=""')).toEqual([]);
    expect(dislikeLogins("# REVIEW_DISLIKE_LOGINS=octo")).toEqual([]);
  });
});
