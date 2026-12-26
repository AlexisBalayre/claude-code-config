import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const SKILL_DIR = resolve(import.meta.dirname, "../../../../plugins/review/skills/pr-ci-review");
const SKILL = readFileSync(join(SKILL_DIR, "SKILL.md"), "utf8");
const POINTER = "${CLAUDE_PLUGIN_ROOT}/skills/pr-ci-review/";

/** What must be in the sentence that names each sibling, so a run knows when to open it. */
const CONDITIONS: Record<string, string> = {
  "DEPTH.md": "`Depth: standard` with `Areas: gated` is the roster above. Otherwise, `Read`",
  "LATER-ROUNDS.md": "When the Mode line names a prior record, `Read`",
  "REVIEW.md": "the round and merge rules,",
};

describe("pr-ci-review's sibling files", () => {
  const siblings = readdirSync(SKILL_DIR)
    .filter((name) => name.endsWith(".md") && name !== "SKILL.md")
    .sort();

  it("are the ones with a condition here", () => {
    expect(siblings).toEqual(Object.keys(CONDITIONS).sort());
  });

  it.each(siblings)("%s is named by its full path, on a line that says when to open it", (name) => {
    const line = SKILL.split("\n").find((text) => text.includes(`${POINTER}${name}`));
    expect(line).toContain(CONDITIONS[name]);
  });

  it("names REVIEW.md on its pointer line only, so a first round needs no unread file", () => {
    const lines = SKILL.split("\n").filter((text) => text.includes("REVIEW.md"));
    expect(lines).toEqual([expect.stringContaining(`${POINTER}REVIEW.md`)]);
  });
});

describe("pr-ci-review's reviewer table", () => {
  it("starts each reviewer at its manifest's model and effort, medium where it names none", () => {
    const agents = join(SKILL_DIR, "../../agents");
    const rows = [...SKILL.matchAll(/^\| `review:(review-[a-z]+)` \| (\w+), (\w+) \|/gm)];
    expect(rows).toHaveLength(7);
    for (const [, name, model, effort] of rows) {
      const manifest = readFileSync(join(agents, `${name}.md`), "utf8");
      expect([name, model, effort]).toEqual([
        name,
        /^model: (\w+)$/m.exec(manifest)?.[1],
        /^effort: (\w+)$/m.exec(manifest)?.[1] ?? "medium",
      ]);
    }
  });
});
