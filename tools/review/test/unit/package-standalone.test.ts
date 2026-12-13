import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";

import { describe, expect, it } from "vitest";

const PACKAGE = resolve(import.meta.dirname, "../..");
// In two pieces, so this file's own source holds no match.
const CRATE = ["hooks", "rs"].join("-");

describe("tools/review", () => {
  it("names no file of the hooks crate, which a project that copies the package does not have", () => {
    const naming = ["bin", "src", "test"].flatMap((dir) =>
      readdirSync(join(PACKAGE, dir), { recursive: true, encoding: "utf8" })
        .map((entry) => join(PACKAGE, dir, entry))
        .filter((path) => statSync(path).isFile() && readFileSync(path, "utf8").includes(CRATE)),
    );
    expect(naming).toEqual([]);
  });
});
