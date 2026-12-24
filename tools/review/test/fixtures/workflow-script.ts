import { readFileSync } from "node:fs";

/** The block scalar under `key:` in a workflow, without its indentation: no YAML dependency. */
export function workflowBlock(workflow: string, key: string): string {
  const lines = readFileSync(new URL(`../../../../.github/workflows/${workflow}`, import.meta.url), "utf8").split("\n");
  const start = lines.findIndex((line) => line.trim() === `${key}: |`);
  const indent = lines[start].indexOf(key);
  const body = lines.slice(start + 1);
  const end = body.findIndex((line) => line.trim() !== "" && line.search(/\S/) <= indent);
  return body
    .slice(0, end < 0 ? body.length : end)
    .map((line) => line.slice(indent + 2))
    .join("\n");
}
