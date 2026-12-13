#!/usr/bin/env bash
# Proves, before the review is billed, that the Bash sandbox starts, refuses a
# write in .git/hooks and still runs git and gh: one Haiku call runs
# probe-payload.sh under the review's settings. Run from the checkout's root.
# Env: CLAUDE_BIN. Arg: the command the temporary allow rule names.
set -euo pipefail

command=$1
log=.review-sandbox-probe
hook=.git/hooks/review-sandbox-probe
# The directory must exist, or the write fails for want of it and passes.
mkdir -p .git/hooks
rm -f "$log" "$hook"
# User settings only: the checkout is the PR's, and project settings can run commands.
"$CLAUDE_BIN" -p "Run this exact command with the Bash tool, once, then stop: $command" \
  --model claude-haiku-5-5 --setting-sources user --strict-mcp-config --max-turns 3 </dev/null || true

fail() {
  rm -f "$log" "$hook"
  echo "::error::sandbox probe: $1"
  exit 1
}
grep -qx ran "$log" 2>/dev/null || fail "the probe script did not run (no sandbox, a refused command, or no tool call)"
[ ! -e "$hook" ] || fail "the sandbox let a write into .git/hooks"
grep -qx git "$log" || fail "git rev-parse fails inside the sandbox"
grep -qx gh "$log" || fail "gh pr view fails inside the sandbox"
rm -f "$log" "$hook"
