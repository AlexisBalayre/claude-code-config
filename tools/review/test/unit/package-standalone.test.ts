import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";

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
});
