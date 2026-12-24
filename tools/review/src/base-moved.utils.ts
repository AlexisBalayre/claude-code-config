/**
 * The `pending` description that replaces the verdict of a round whose pull
 * request changed base while it ran, or null when `viewBase` still answers
 * `reviewed`. `claude-review-base-change.yml` marks the head pending at the
 * retarget but keeps any status this PR posted after it, such as that verdict. A
 * base that cannot be read counts as moved. An empty `reviewed` checks nothing.
 */
export function movedBaseDescription(reviewed: string, viewBase: () => string): string | null {
  if (!reviewed) return null;
  try {
    if ((JSON.parse(viewBase()) as { baseRefName?: unknown }).baseRefName === reviewed) return null;
  } catch {
    process.stdout.write("::warning::could not read the pull request's base\n");
  }
  // The text of claude-review-base-change.yml: GitHub refuses a description over 140 characters.
  const ref = reviewed.replace(/[^\x20-\x7e]/g, "?").slice(0, 40);
  return `base changed from ${ref}; comment @claude review full`;
}
