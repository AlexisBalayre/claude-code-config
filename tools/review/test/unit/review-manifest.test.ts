import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const file = (path: string) => fileURLToPath(new URL(`../../../../${path}`, import.meta.url));
const read = (path: string) => readFileSync(file(path), "utf8");

// Never written with its colon here, which would list this file among the slots left to fill.
const SLOT = "TODO(adapt)";

// The lines the skill would take as rules from a manifest that still holds its slot line. A filled
// one has dropped that line and may hold anything.
const rulesInSkeleton = (manifest: string) =>
  manifest.includes(`${SLOT}:`)
    ? manifest
        .replace(/<!--[\s\S]*?-->/g, "")
        .split("\n")
        .filter((line) => line.trim() && !line.startsWith("#"))
    : [];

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
    // The shipped skeleton is a heading and comments, which the skill reads as unset. A repository
    // may also hold no manifest at all.
    const manifest = existsSync(file(".claude/review-manifest.md")) ? read(".claude/review-manifest.md") : "";
    expect(rulesInSkeleton(manifest), `delete the ${SLOT} line of a filled .claude/review-manifest.md`).toEqual([]);
  });

  it("takes a project's rules once the slot line is gone", () => {
    const rule = "- A sensitive route uses `requireAuth`.";
    expect(rulesInSkeleton(`# Review manifest\n\n${rule}\n`)).toEqual([]);
    expect(rulesInSkeleton(`# Review manifest\n<!--\n${SLOT}: write them.\n-->\n${rule}\n`)).toEqual([rule]);
  });
});
