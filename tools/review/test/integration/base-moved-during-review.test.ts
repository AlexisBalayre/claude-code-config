import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { verdictFile } from "../fixtures/verdict-file";

const PACKAGE_DIR = resolve(import.meta.dirname, "../..");

const VERDICT = JSON.stringify({
  reviewers_spawned: ["correctness"],
  reviewers_returned: ["correctness"],
  review_mode: "full",
  incremental_from_sha: null,
  prior_importants: [],
  findings: [],
  refuted_findings: [],
  process_issues: [],
});

/** Runs a review script with `gh` stubbed by `stub`, which may use `$dir`. */
function run(script: string, dir: string, stub: string, env: Record<string, string>) {
  writeFileSync(join(dir, "gh"), `#!/bin/sh\ndir="${dir}"\n${stub}`);
  chmodSync(join(dir, "gh"), 0o755);
  writeFileSync(join(dir, "gh.log"), "");
  writeFileSync(join(dir, "output"), "");
  const { GITHUB_STEP_SUMMARY: _summary, ...inherited } = process.env;
  spawnSync(join(PACKAGE_DIR, "node_modules/.bin/tsx"), [join(PACKAGE_DIR, "src", script)], {
    cwd: PACKAGE_DIR,
    encoding: "utf8",
    env: {
      ...inherited,
      PATH: `${dir}:${inherited.PATH ?? ""}`,
      GITHUB_REPOSITORY: "owner/repo",
      GITHUB_RUN_ID: "1",
      GITHUB_OUTPUT: join(dir, "output"),
      REVIEW_PR_NUMBER: "1",
      ...env,
    },
  });
  return {
    calls: readFileSync(join(dir, "gh.log"), "utf8").split("\n").filter(Boolean),
    output: readFileSync(join(dir, "output"), "utf8"),
  };
}

/**
 * Posts a clean round reviewed against `main`. Each read of the PR's base takes the next of
 * `bases`, and the read past the last one fails.
 */
function post(bases: string[], env: Record<string, string> = {}) {
  const dir = mkdtempSync(join(tmpdir(), "review-base-"));
  writeFileSync(join(dir, "bases"), bases.map((base) => `${base}\n`).join(""));
  const { calls } = run(
    "post-review.script.ts",
    dir,
    // Every body is read: a stub that exits first breaks the poster's write (EPIPE).
    `input=
case "$*" in *--input*) input=$(cat) ;; esac
case "$*" in
  *baseRefName*)
    echo "$*" >> "$dir/gh.log"
    base=$(head -n 1 "$dir/bases")
    sed 1d "$dir/bases" > "$dir/rest" && mv "$dir/rest" "$dir/bases"
    [ -n "$base" ] || exit 1
    printf '{"baseRefName":"%s"}\\n' "$base" ;;
  *statuses/*) printf '%s %s\\n' "$*" "$input" >> "$dir/gh.log" ;;
  *--json\\ comments*) echo '{"comments":[]}' ;;
  *--paginate*) ;;
  *) echo '{}' ;;
esac
`,
    {
      GITHUB_WORKSPACE: dir,
      REVIEW_COMMIT_SHA: "0".repeat(40),
      REVIEW_BASE_REF: "main",
      REVIEW_MERGE_BASE: "",
      REVIEW_PARTIAL: "false",
      REVIEW_STEP_OUTCOME: "success",
      REVIEW_EXECUTION_FILE: "",
      REVIEW_VERDICT_FILE: verdictFile(VERDICT),
      REVIEW_POSTED_OUTPUT: join(dir, "posted.json"),
      ...env,
    },
  );
  return {
    handOff: JSON.parse(readFileSync(join(dir, "posted.json"), "utf8")) as { base_ref?: string },
    baseReads: calls.filter((call) => call.includes("baseRefName")).length,
    statuses: calls
      .filter((call) => call.includes("statuses/"))
      .map((call) => JSON.parse(call.slice(call.indexOf("--input - ") + 10)) as { state: string; description: string }),
  };
}

const PENDING = { state: "pending", description: "base changed from main; comment @claude review full" };

// Each case spawns the script, which a loaded machine stretches past vitest's 5 s default.
describe("a round whose PR changed base while it ran", { timeout: 90_000 }, () => {
  it("hands the reviewed base to the metrics step", () => {
    expect(post(["main", "main"]).handOff.base_ref).toBe("main");
  });

  it("writes the verdict when the base has not moved", () => {
    const { statuses } = post(["main", "main"]);
    expect(statuses).toMatchObject([{ state: "success" }]);
  });

  it.each([
    ["a clean round", {}],
    ["a round with no verdict", { REVIEW_STEP_OUTCOME: "failure" }],
  ] satisfies [string, Record<string, string>][])("leaves %s pending when the base moved before the write", (_label, env) => {
    expect(post(["release"], env).statuses).toMatchObject([PENDING]);
  });

  it("sets the head back to pending when the base moves as the verdict is written", () => {
    expect(post(["main", "release"]).statuses).toMatchObject([{ state: "success" }, PENDING]);
  });

  it.each([
    ["before the write", [], [PENDING]],
    ["after it", ["main"], [{ state: "success" }, PENDING]],
  ])("leaves the head pending when the base cannot be read %s", (_label, bases, expected) => {
    expect(post(bases).statuses).toMatchObject(expected);
  });

  it("cuts a long ref so that GitHub takes the description", () => {
    const ref = `release/${"x".repeat(60)}`;
    const { statuses } = post(["main"], { REVIEW_BASE_REF: ref });
    expect(statuses[0].description).toBe(`base changed from ${ref.slice(0, 40)}; comment @claude review full`);
  });

  it("leaves the status of a partial pass alone", () => {
    expect(post(["release"], { REVIEW_PARTIAL: "true" })).toMatchObject({ baseReads: 0, statuses: [] });
  });

  it("reads no base when the preflight named none", () => {
    const posted = post([], { REVIEW_BASE_REF: "" });
    expect(posted.baseReads).toBe(0);
    expect(posted.statuses).toMatchObject([{ state: "success" }]);
  });
});

describe("the base a round was reviewed against", { timeout: 90_000 }, () => {
  it("is the one the preflight computed the merge base from", () => {
    const dir = mkdtempSync(join(tmpdir(), "review-base-"));
    const work = join(dir, "work");
    mkdirSync(work);
    // The machine's own git config (signing, hooks) stays out of the fixture.
    const env = { GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" };
    const git = (...args: string[]) =>
      execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...args], {
        cwd: work,
        encoding: "utf8",
        env: { ...process.env, ...env },
      }).trim();
    git("init", "-q");
    git("commit", "-q", "--allow-empty", "-m", "c");
    git("update-ref", "refs/remotes/origin/stack", "HEAD");
    const { output } = run(
      "review-preflight.script.ts",
      dir,
      `case "$*" in
  *headRefOid*) echo '{"headRefOid":"${git("rev-parse", "HEAD")}"}' ;;
  *baseRefName*) echo '{"baseRefName":"stack"}' ;;
esac
`,
      {
        ...env,
        GITHUB_WORKSPACE: work,
        GITHUB_WORKFLOW_REF: "",
        REVIEW_DEFAULT_BRANCH: "main",
        REVIEW_TRIGGER: "opened",
        REVIEW_COMMENT: "",
        REVIEW_BEFORE_SHA: "",
        REVIEW_AFTER_SHA: "",
      },
    );
    expect(output).toContain("\nbase_ref=stack\n");
  });

  it("is handed to the poster by the workflow", () => {
    const workflow = readFileSync(
      fileURLToPath(new URL("../../../../.github/workflows/claude-code-review.yml", import.meta.url)),
      "utf8",
    );
    const poster = /- name: Post review\n.*?src\/post-review\.script\.ts/s.exec(workflow)?.[0];
    expect(workflow).toContain("base_ref: ${{ steps.preflight.outputs.base_ref }}");
    expect(poster).toContain("REVIEW_BASE_REF: ${{ needs.review-gate.outputs.base_ref }}");
  });
});
