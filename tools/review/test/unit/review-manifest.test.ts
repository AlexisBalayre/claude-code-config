import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const read = (path: string) => readFileSync(fileURLToPath(new URL(`../../../../${path}`, import.meta.url)), "utf8");

describe("the review manifest", () => {
  const skill = read("plugins/review/skills/pr-ci-review/SKILL.md");

  it("is read from the default branch the workflow names, not from the checkout", () => {
    expect(read(".github/workflows/claude-code-review.yml")).toContain(
      "Default branch: ${{ github.event.repository.default_branch }}",
    );
    expect(skill).toContain("git show refs/remotes/origin/<name>:.claude/review-manifest.md");
  });

  it("changes nothing when unset", () => {
    expect(skill).toContain("git saying the path does not exist in that ref");
    expect(skill).toContain("means there is no manifest: brief without it");
    // The shipped skeleton is a heading and comments, which the skill reads as unset.
    const skeleton = read(".claude/review-manifest.md").replace(/<!--[\s\S]*?-->/g, "");
    expect(skeleton.split("\n").filter((line) => line.trim() && !line.startsWith("#"))).toEqual([]);
  });
});
