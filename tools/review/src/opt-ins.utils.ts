import { positiveInt, reviewableChanges } from "./preflight.utils";

/**
 * The review's opt-ins, each off unless its key is set in the default branch's
 * `.claude/project.env`: a PR or its base must not switch its own review off.
 */

// Reviewed however small the change, the reviewer's own code, the guards' and
// the attributes that shape its diffs included; REVIEW_NEVER_SMALL_PATHS adds to
// these. Any case: a macOS checkout writes `.Claude/x` into `.claude/`.
const NEVER_SMALL =
  /^(\.github|\.claude|(vendor\/claude-code-config\/)?plugins\/(guards|lead-board|review)|tools\/review|tools\/hooks-rs)\/|^setup\.sh$|(^|\/)\.gitattributes$/i;
const REGULAR_FILE = ["100644", "100755"];
// The only files that count no line toward the skip. Whole names, not the shapes
// the reviewers' count leaves out: a hand-written file can take any of those.
const LOCKFILES =
  /(^|\/)(package-lock\.json|pnpm-lock\.yaml|go\.sum|(yarn|bun|deno|Cargo|poetry|uv|pdm|pixi|Pipfile|Gemfile|composer|mix|Podfile|pubspec|flake)\.lock)$/;

/**
 * The key's last assignment as the shell takes it, `export` and a trailing
 * comment included: "" when unset, null when this reader cannot take the value.
 */
function setting(profile: string, key: string): string | null {
  const line = profile.match(new RegExp(`^[ \\t]*(?:export[ \\t]+)?${key}=.*$`, "gm"))?.pop();
  if (line === undefined) return "";
  const value = /=(?:'([^']*)'|"((?:[^"\\]|\\.)*)"|([^\s'"]*))(?:[ \t]+#.*)?[ \t\r]*$/.exec(line);
  if (!value) return null;
  return value[1] ?? value[2]?.replace(/\\(["\\$`])/g, "$1") ?? value[3] ?? "";
}

/**
 * The logins of `REVIEW_DISLIKE_LOGINS`, lowercased, comma or space separated, each with one
 * leading `@` dropped. Read as `ready-check` reads them: a login holds no `#` and no quote.
 */
export function dislikeLogins(profile: string): string[] {
  const value = (setting(profile, "REVIEW_DISLIKE_LOGINS") ?? "").split("#")[0];
  return value
    .toLowerCase()
    .split(/[\s,]+/)
    .map((login) => login.replace(/^@/, ""))
    .filter(Boolean);
}

/**
 * Whether `REVIEW_HOLD_READY_PUSHES` holds a push to a ready PR for a comment:
 * only `true` does, and null is a value this reader cannot take.
 */
export function holdReadyPushes(profile: string): boolean | null {
  const value = setting(profile, "REVIEW_HOLD_READY_PUSHES");
  return value === null ? null : value === "true";
}

/**
 * The changed lines of a PR under `REVIEW_SMALL_PR_LINES`, lockfiles aside, or
 * null when it gets its review: the key unset or 0, the PR not under it, or a
 * change a line count cannot size (a never-small path
 * on either side of a rename, a binary, an empty file, a mode change, a link or
 * a submodule). `rawZ` and `numstatZ` are `git diff -z -M` of the whole PR.
 */
export function smallPrLines(args: { profile: string; rawZ: string; numstatZ: string }): number | null {
  const { profile, rawZ, numstatZ } = args;
  const limit = positiveInt(setting(profile, "REVIEW_SMALL_PR_LINES") ?? "", 0);
  if (limit === 0) return null;

  let project: RegExp | null = null;
  const pattern = setting(profile, "REVIEW_NEVER_SMALL_PATHS");
  if (pattern === null) return null; // the paths it meant to protect are unknown
  try {
    project = pattern ? new RegExp(pattern, "i") : null;
  } catch {
    return null; // the paths it meant to protect are unknown
  }
  const tokens = rawZ.split("\0");
  for (let i = 0; i < tokens.length; i += 1) {
    const entry = /^:(\d{6}) (\d{6}) \S+ \S+ ([A-Z])\d*$/.exec(tokens[i]);
    if (!entry) continue;
    const [, from, to, status] = entry;
    const paths = tokens.slice(i + 1, i + (status === "R" ? 3 : 2));
    i += paths.length;
    if (paths.some((path) => NEVER_SMALL.test(path) || project?.test(path))) return null;
    const modes = [from, to].filter((mode) => mode !== "000000");
    if (modes.some((mode) => !REGULAR_FILE.includes(mode) || mode !== modes[0])) return null;
  }
  // A binary counts `-`; `0 0` with a path (a rename leaves it empty) is an empty file.
  if (numstatZ.split("\0").some((token) => /^(-\t-\t|0\t0\t.)/.test(token))) return null;

  const { lines } = reviewableChanges(numstatZ, "", LOCKFILES);
  return lines < limit ? lines : null;
}
