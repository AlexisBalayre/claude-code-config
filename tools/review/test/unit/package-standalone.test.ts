import { execFile } from "node:child_process";
import { cpSync, mkdtempSync, readdirSync, readFileSync, statSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { promisify } from "node:util";

import { describe, expect, it } from "vitest";

const PACKAGE = resolve(import.meta.dirname, "../..");
// In two pieces, so this file's own source holds no match.
const CRATE = ["hooks", "rs"].join("-");
// The one exception: the small-PR skip always reviews the crate's directory. A
// path pattern that matches nothing in a copying project asks for no file there.
// Each text is excused once, in its own file.
const EXCEPTIONS: Record<string, string> = {
  "src/opt-ins.utils.ts": String.raw`|tools\/${CRATE})\/|`,
  "test/integration/small-pr-skip.test.ts": `"tools/${CRATE}/src/x.rs"`,
};

describe("tools/review", () => {
  it("names no file of the hooks crate, which a project that copies the package does not have", () => {
    const naming = ["bin", "src", "test"].flatMap((dir) =>
      readdirSync(join(PACKAGE, dir), { recursive: true, encoding: "utf8" })
        .map((entry) => join(dir, entry))
        .filter((file) => {
          const path = join(PACKAGE, file);
          return statSync(path).isFile() && readFileSync(path, "utf8").replace(EXCEPTIONS[file] ?? "", "").includes(CRATE);
        }),
    );
    expect(naming).toEqual([]);
  });

  // What the adoption guide copies, and no more: a test that reads another file of this repository
  // fails here. This file is left out of the nested run, which would otherwise start another.
  it("passes its suite in a project that holds only what the adoption guide copies", { timeout: 300_000 }, async () => {
    const project = mkdtempSync(join(tmpdir(), "adopter-"));
    const copy = join(project, "tools/review");
    cpSync(PACKAGE, copy, { recursive: true, filter: (path) => basename(path) !== "node_modules" });
    symlinkSync(join(PACKAGE, "node_modules"), join(copy, "node_modules"));
    for (const path of ["plugins/review", ".github/workflows/claude-code-review.yml"]) {
      cpSync(join(PACKAGE, "../..", path), join(project, path), { recursive: true });
    }
    await promisify(execFile)("git", ["init", "-q", project]);
    // This run shares the machine with the suite that started it: fewer workers and longer timeouts.
    const args = ["run", "--exclude", "test/unit/package-standalone.test.ts", "--maxWorkers=2", "--testTimeout=60000"];
    // A failed run's error holds stderr only, and vitest writes part of its report to stdout.
    const run = await promisify(execFile)(join(copy, "node_modules/.bin/vitest"), args, {
      cwd: copy,
      maxBuffer: 1 << 26,
    }).catch((error) => Promise.reject(new Error(`${error.stdout}${error.stderr}`)));
    expect(run.stdout).toContain("passed");
  });
});
