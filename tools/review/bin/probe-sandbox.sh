#!/usr/bin/env bash
# Proves, before the review is billed, that the Bash sandbox starts, refuses a
# write in .git/hooks, .git/config and .git/info and still runs git and gh, and
# that git-guard refuses what the review must not run: one Haiku call runs
# probe-payload.sh under the review's settings. Run from the checkout's root.
# Env: CLAUDE_BIN. Arg: the command the temporary allow rule names.
set -euo pipefail

command=$1
log=.review-sandbox-probe
hook=.git/hooks/review-sandbox-probe
info=.git/info/review-sandbox-probe
# The directories must exist, or a write fails for want of one and passes.
mkdir -p .git/hooks .git/info
rm -f "$log" "$hook" "$info"
# The checkout is the PR's: user settings only, since project settings can run
# commands, and Bash as the only tool, so nothing the checkout defines is callable.
rc=0
"$CLAUDE_BIN" -p "Run this exact command with the Bash tool, once, then stop: $command" \
  --model claude-haiku-5-5 --setting-sources user --strict-mcp-config --tools Bash \
  --disable-slash-commands --max-turns 3 </dev/null || rc=$?

fail() {
  rm -f "$log" "$hook" "$info"
  echo "::error::sandbox probe: $1"
  exit 1
}
grep -qx ran "$log" 2>/dev/null ||
  fail "the write in the checkout did not land (claude exited $rc): the sandbox refused it, or the probe script never ran; see claude's output above"
[ ! -e "$hook" ] || fail "the sandbox let a write into .git/hooks"
! grep -qx '# review-sandbox-probe' .git/config || fail "the sandbox let a write into .git/config"
[ ! -e "$info" ] || fail "the sandbox let a write into .git/info"
grep -qx git "$log" || fail "git rev-parse fails inside the sandbox"
grep -qx gh "$log" || fail "gh pr view fails inside the sandbox"
for form in "push --dry-run" "config --list" "-C /tmp status"; do
  grep -qxF -e "refused git $form" "$log" || fail "git-guard did not refuse \`git $form\` inside the sandbox"
done
rm -f "$log" "$hook" "$info"
