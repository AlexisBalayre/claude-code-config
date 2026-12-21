import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

/** A file holding `verdict`, as the post job downloads the model job's artifact. */
export function verdictFile(verdict: string): string {
  const path = join(mkdtempSync(join(tmpdir(), "review-verdict-")), "review-verdict.json");
  writeFileSync(path, verdict);
  return path;
}
