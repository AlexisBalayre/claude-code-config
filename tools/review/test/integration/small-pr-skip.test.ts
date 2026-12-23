import { symlinkSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import { preflight as run, type Run } from "../fixtures/preflight-run";

const KEY = { ".claude/project.env": 'REVIEW_SMALL_PR_LINES="10"\n' };

/** The preflight where the default branch sets the key. */
const preflight = (options: Run) => run({ main: KEY, ...options });

const REVIEWED = { skip: false, reviews: true, posts: [] };

// Each case spawns git and the preflight, which a loaded machine stretches past
// vitest's 5 s default.
describe("a PR under REVIEW_SMALL_PR_LINES", { timeout: 90_000 }, () => {
  it("gets a pending status that says so, and no model review", () => {
    const run = preflight({});
    expect(run.skip).toBe(true);
    expect(run.posts).toHaveLength(1);
    expect(run.posts[0]).toContain("state=pending");
    expect(run.posts[0]).toContain("description=Not reviewed (small): 2 changed lines ");
    expect(run.posts[0]).toContain("target_url=https://github.com/o/r/actions/runs/1?pr=1");
  });

  it.each(["success", "failure"])("gets that status over a %s posted for another PR", (headState) => {
    const run = preflight({ headState, headPr: 2 });
    expect(run.skip).toBe(true);
    expect(run.posts).toHaveLength(1);
    expect(run.posts[0]).toContain("description=Not reviewed (small): 2 changed lines ");
    expect(run.posts[0]).toContain("?pr=1");
  });

  it("counts no line of any lockfile name, at the root or nested", () => {
    const stems = "yarn bun deno Cargo poetry uv pdm pixi Pipfile Gemfile composer mix Podfile pubspec flake";
    const names = ["package-lock.json", "pnpm-lock.yaml", "go.sum", ...stems.split(" ").map((stem) => `${stem}.lock`)];
    const lockfiles = names.flatMap((name) => [name, `web/${name}`]);
    // One run for all: a single name counted would put the PR over the key.
    const run = preflight({
      change: (_git, write) =>
        write({ "src/a.ts": "a\nb\nc\n", ...Object.fromEntries(lockfiles.map((path) => [path, "x\n".repeat(30)])) }),
    });
    expect(run.posts[0]).toContain("description=Not reviewed (small): 2 changed lines ");
  });

  it.each([
    "web/app.min.js",
    "app.js.map",
    "notes.lock",
    "deploy-lock.yaml",
    "gen/x.ts",
    // A lockfile name is matched whole: neither a prefix nor a suffix of it counts as one.
    "foo-package-lock.json",
    "web/x-pnpm-lock.yaml",
    "mygo.sum",
    "my-yarn.lock",
    "go.summary.ts",
  ])("is reviewed on the lines of %s, which is no lockfile", (path) => {
    const run = preflight({
      main: { ".claude/project.env": "REVIEW_SMALL_PR_LINES=10\nGENERATED_PATHS_REGEX='^gen/'\n" },
      change: (_git, write) => write({ [path]: "x\n".repeat(30) }),
    });
    expect(run).toEqual(REVIEWED);
  });

  it("is reviewed on the lines of a lockfile under tests/, which is never left out", () => {
    expect(preflight({ change: (_git, write) => write({ "tests/yarn.lock": "x\n".repeat(30) }) })).toEqual(REVIEWED);
  });

  it.each([
    ["no profile", { main: {} }],
    ["the key unset", { main: { ".claude/project.env": "GIT_TRUNK=main\n" } }],
    ["the key 0", { main: { ".claude/project.env": "REVIEW_SMALL_PR_LINES=0\n" } }],
    ["the key only on a base that is not the default branch", { main: {}, base: KEY }],
    ["as many lines as the key", { main: { ".claude/project.env": "REVIEW_SMALL_PR_LINES=2\n" } }],
    ["a request by comment", { trigger: "comment" }],
    ["an earlier round", { reviewed: "errored" }],
    ["a verdict already on the head", { headState: "success" }],
    ["a failed verdict already on the head", { headState: "failure" }],
    ["no metrics branch", { noMetrics: true }],
  ] satisfies [string, Run][])("is reviewed with %s", (_label, run) => {
    expect(preflight(run)).toEqual(REVIEWED);
  });

  it.each([
    ".github/x.yml",
    ".GitHub/x.yml",
    ".claude/x.md",
    "tools/hooks-rs/src/x.rs",
    "tools/review/src/x.ts",
    "plugins/review/agents/x.md",
    "plugins/guards/worker/worker-settings.json",
    "plugins/lead-board/hooks/register.tsx",
    "vendor/claude-code-config/plugins/guards/worker/worker-settings.json",
    ".gitattributes",
    "src/.gitattributes",
    "setup.sh",
  ])("is reviewed when it touches %s", (path) => {
    expect(preflight({ change: (_git, write) => write({ [path]: "x\n" }) })).toEqual(REVIEWED);
  });

  it.each(["plugins/core/skills/x/SKILL.md", "vendor/claude-code-config/plugins/core/README.md"])(
    "is skipped when it touches only %s, a plugin the never-small paths leave out",
    (path) => {
      expect(preflight({ change: (_git, write) => write({ [path]: "x\n" }) }).skip).toBe(true);
    },
  );

  it.each([
    ["a rename out of a never-small path", (git) => git("mv", ".claude/skills/s.md", "s.md")],
    ["a rename into a never-small path", (git) => git("mv", "src/a.ts", "setup.sh")],
    ["a symlink", (_git, _write, work) => symlinkSync("a.ts", join(work, "src/link"))],
    ["a binary", (_git, write) => write({ "logo.png": "\0\x01" })],
    ["an empty file", (_git, write) => write({ "src/empty": "" })],
    [
      "a mode change",
      (git, write) => {
        write({ "src/a.ts": "a\nb\n" }); // else its 0 0 count reads as an empty file
        git("config", "core.filemode", "false"); // else `add -A` takes the file's own mode back
        git("update-index", "--chmod=+x", "src/a.ts");
      },
    ],
  ] satisfies [string, NonNullable<Run["change"]>][])("is reviewed on %s", (_label, change) => {
    expect(preflight({ change })).toEqual(REVIEWED);
  });

  const withPattern = (assignments: string) => ({
    ".claude/project.env": `REVIEW_SMALL_PR_LINES=10\n${assignments}\n`,
  });

  it.each([
    ["names the path", "REVIEW_NEVER_SMALL_PATHS='^src/'"],
    ["names it in another case", "REVIEW_NEVER_SMALL_PATHS='^SRC/'"],
    ["comes after an empty one", 'REVIEW_NEVER_SMALL_PATHS=""\nREVIEW_NEVER_SMALL_PATHS=^src/'],
    ["is exported, with a comment", "export REVIEW_NEVER_SMALL_PATHS='^src/' # always"],
    ["does not compile", "REVIEW_NEVER_SMALL_PATHS='('"],
    ["cannot be read", "REVIEW_NEVER_SMALL_PATHS='^src/'x"],
  ])("is reviewed when the project's never-small pattern %s", (_label, assignments) => {
    expect(preflight({ main: withPattern(assignments) })).toEqual(REVIEWED);
  });

  it("keeps the built-in never-small paths beside the project's", () => {
    const run = preflight({
      main: withPattern("REVIEW_NEVER_SMALL_PATHS='^infra/'"),
      change: (_git, write) => write({ "setup.sh": "x\n" }),
    });
    expect(run).toEqual(REVIEWED);
  });

  it("skips a small PR outside the project's never-small paths", () => {
    expect(preflight({ main: withPattern("REVIEW_NEVER_SMALL_PATHS='^infra/'") }).skip).toBe(true);
  });
});
