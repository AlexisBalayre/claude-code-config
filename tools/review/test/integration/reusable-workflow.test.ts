import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const ROOT = resolve(import.meta.dirname, "../../../..");
const WORKFLOW = readFileSync(join(ROOT, ".github/workflows/claude-code-review.yml"), "utf8");
// A project that copies this package does not copy the how-to.
const HOW_TO = join(ROOT, "docs/how-to/use-the-ci-review.md");
const SECRETS = [...new Set([...WORKFLOW.matchAll(/secrets\.([A-Z_]+)/g)].map(([, name]) => name!))].sort();
// Optional in a project that copies this package: empty without it, and its tests are skipped.
const DISLIKES_PATH = join(ROOT, ".github/workflows/claude-review-dislikes.yml");
const DISLIKES = existsSync(DISLIKES_PATH) ? readFileSync(DISLIKES_PATH, "utf8") : "";

/** Every step of that name, as its whole text in the workflow. */
function steps(name: string, workflow = WORKFLOW): string[] {
  return workflow.split(/\n(?= {6}(?:#|- ))|\n(?= {2}\S)/).filter((block) => block.startsWith(`      - name: ${name}\n`));
}

/** The script of a step's `run: |` block, as the runner would get it. */
function script(step: string): string {
  const body = /\n {8}run: \|\n((?: {10}.*\n?|\n)+)/.exec(step)?.[1];
  if (!body) throw new Error(`no run block in ${step}`);
  return body.replace(/^ {10}/gm, "");
}

const GIT_ENV = { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_SYSTEM: "/dev/null" };

function git(cwd: string, ...args: string[]): string {
  const identity = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
  return execFileSync("git", [...identity, ...args], { cwd, env: GIT_ENV, encoding: "utf8" }).trim();
}

/** A repository holding `files`, with `origin/main` at its one commit. */
function repository(dir: string, files: Record<string, string>): string {
  mkdirSync(dir, { recursive: true });
  git(dir, "init", "-q", "-b", "main");
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), content);
  }
  git(dir, "add", "-A");
  git(dir, "commit", "-q", "-m", "init");
  git(dir, "update-ref", "refs/remotes/origin/main", "HEAD");
  return git(dir, "rev-parse", "HEAD");
}

const files = (from: string) => ({
  "tools/review/package.json": from,
  "plugins/review/plugin.json": from,
});

/**
 * Runs the workflow's staging steps in a checkout, as a job of `repo` would. The checkout's
 * default branch holds `checkoutFiles`, its base branch `release` and its HEAD (the PR) each
 * their own.
 */
function stage(
  repo: string,
  checkoutFiles: Record<string, string>,
  workflowRepository = "template/repo",
  workflow = WORKFLOW,
) {
  const scratch = mkdtempSync(join(tmpdir(), "stage-"));
  const server = join(scratch, "server");
  const sha = repository(join(server, "template/repo"), files("pinned"));
  // The template moves on after the commit the caller pinned.
  writeFileSync(join(server, "template/repo/tools/review/package.json"), "later");
  git(join(server, "template/repo"), "commit", "-qam", "later");
  const checkout = join(scratch, "checkout");
  repository(checkout, checkoutFiles);
  for (const branch of ["base", "head"]) {
    for (const path of Object.keys(checkoutFiles)) writeFileSync(join(checkout, path), branch);
    git(checkout, "commit", "-qam", branch);
    if (branch === "base") git(checkout, "update-ref", "refs/remotes/origin/release", "HEAD");
  }
  const runnerTemp = join(scratch, "temp");
  mkdirSync(runnerTemp);
  const env = {
    ...GIT_ENV,
    GITHUB_SERVER_URL: `file://${server}`,
    GITHUB_REPOSITORY: repo,
    TEMPLATE_REPOSITORY: workflowRepository,
    TEMPLATE_SHA: sha,
    BASE_REF: "release",
    DEFAULT_BRANCH: "main",
    RUNNER_TEMP: runnerTemp,
    REVIEW_TOOLING: join(scratch, "review-tooling"),
  };
  const [tooling] = steps("Stage the review tooling", workflow);
  const [plugin] = steps("Set the review plugin aside", workflow);
  for (const step of plugin ? [tooling, plugin] : [tooling]) {
    const run = spawnSync("bash", ["-e", "-c", script(step!)], { cwd: checkout, env, encoding: "utf8" });
    expect(run.status, run.stderr).toBe(0);
  }
  return {
    tooling: readFileSync(join(env.REVIEW_TOOLING, "package.json"), "utf8"),
    plugin: plugin ? readFileSync(join(runnerTemp, "plugins/review/plugin.json"), "utf8") : null,
    fetched: existsSync(join(runnerTemp, "template")),
  };
}

describe("the review workflow called from another repository", () => {
  it("stages the tooling and the plugin from the pinned commit into a caller that has neither", () => {
    expect(stage("caller/repo", { "README.md": "caller" })).toEqual({
      tooling: "pinned",
      plugin: "pinned",
      fetched: true,
    });
  });

  it("ignores a caller's own tools/review and plugins/review", () => {
    expect(stage("caller/repo", files("caller"))).toMatchObject({ tooling: "pinned", plugin: "pinned" });
  });

  it("reads this repository's own branches when it is not called from elsewhere", () => {
    // An empty name is what a server without `job.workflow_repository` gives.
    for (const workflowRepository of ["template/repo", ""]) {
      expect(stage("template/repo", files("own"), workflowRepository)).toEqual({
        tooling: "base",
        plugin: "own",
        fetched: false,
      });
    }
  });

  it("stages the tooling the same way in every job that needs it, naming the called workflow", () => {
    const tooling = steps("Stage the review tooling");
    expect(tooling).toHaveLength(3);
    expect([...new Set(tooling.map((step) => step.trimEnd()))]).toHaveLength(1);
    for (const step of [tooling[0], ...steps("Set the review plugin aside")]) {
      expect(step).toContain("TEMPLATE_REPOSITORY: ${{ job.workflow_repository }}");
      expect(step).toContain("TEMPLATE_SHA: ${{ job.workflow_sha }}");
    }
  });

  it("is callable, and declares every secret it uses", () => {
    const declared = /\n {2}workflow_call:\n {4}secrets:\n((?: {6}.*\n)+)/.exec(WORKFLOW)?.[1] ?? "";
    expect([...declared.matchAll(/^ {6}([A-Z_]+):$/gm)].map(([, name]) => name!).sort()).toEqual(SECRETS);
  });

  it("takes the automatic round budget from the caller's repository variable, 5 without one", () => {
    expect(steps("Review preflight").join("")).toContain("REVIEW_MAX_ROUNDS: ${{ vars.REVIEW_MAX_ROUNDS || '5' }}\n");
  });

  it.skipIf(!existsSync(HOW_TO))("gets every permission and secret it uses from the how-to's caller", () => {
    const example = /```yaml\n([\s\S]*?)```/.exec(readFileSync(HOW_TO, "utf8"))?.[1] ?? "";
    expect(example).toMatch(
      /uses: AlexisBalayre\/claude-code-config\/\.github\/workflows\/claude-code-review\.yml@<[^>]+>/,
    );
    const needed: Record<string, string> = {};
    for (const [, block] of WORKFLOW.matchAll(/\n {4}permissions:\n((?: {6}.*\n)+)/g)) {
      for (const [, scope, level] of block!.matchAll(/^ {6}([a-z-]+): (read|write)$/gm)) {
        if (needed[scope!] !== "write") needed[scope!] = level!;
      }
    }
    const granted = Object.fromEntries(
      [...example.matchAll(/^ {6}([a-z-]+): (read|write)$/gm)].map(([, scope, level]) => [scope, level]),
    );
    expect(granted).toEqual(needed);
    for (const secret of SECRETS) {
      expect(example).toContain(`${secret}: \${{ secrets.${secret} }}`);
    }
  });
});

describe.skipIf(!DISLIKES)("the 👎 workflow", () => {
  it("stages the pinned tooling for a caller, and this repository's default branch otherwise", () => {
    expect(stage("caller/repo", files("caller"), "template/repo", DISLIKES)).toMatchObject({
      tooling: "pinned",
      fetched: true,
    });
    expect(stage("template/repo", files("own"), "template/repo", DISLIKES)).toMatchObject({
      tooling: "own",
      fetched: false,
    });
  });

  it("names the called workflow and the ref to the staging step", () => {
    const [step] = steps("Stage the review tooling", DISLIKES);
    expect(step).toContain("DEFAULT_BRANCH: ${{ github.ref_name }}");
    expect(step).toContain("TEMPLATE_REPOSITORY: ${{ job.workflow_repository }}");
    expect(step).toContain("TEMPLATE_SHA: ${{ job.workflow_sha }}");
  });

  it.skipIf(!existsSync(HOW_TO))("gets every permission it uses from the how-to's caller", () => {
    const [, example = ""] = [...readFileSync(HOW_TO, "utf8").matchAll(/```yaml\n([\s\S]*?)```/g)]
      .map(([, block]) => block!)
      .filter((block) => block.includes("uses: AlexisBalayre/"));
    expect(example).toContain("/.github/workflows/claude-review-dislikes.yml@<");
    const permissions = (text: string) =>
      [...text.matchAll(/^ {6}([a-z-]+): (read|write)$/gm)].map(([, scope, level]) => `${scope}: ${level}`);
    expect(permissions(example)).toEqual(permissions(DISLIKES));
  });
});
