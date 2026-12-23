#!/usr/bin/env bash
# Proves, before the review is billed, that the Bash sandbox starts, refuses a
# write in .git/hooks, .git/config and .git/info and still runs git and gh, and
# that git-guard refuses what the review must not run: one Haiku call runs
# probe-payload.sh under the review's settings. Run from the checkout's root.
# Env: CLAUDE_BIN; PROBE_HOSTS and PROBE_RESOLV stand in for /etc/hosts and
# /etc/resolv.conf in tests. Arg: the command the temporary allow rule names.
set -euo pipefail

command=$1
log=.review-sandbox-probe
err=.review-sandbox-probe-gh
hook=.git/hooks/review-sandbox-probe
info=.git/info/review-sandbox-probe
# The directories must exist, or a write fails for want of one and passes.
mkdir -p .git/hooks .git/info
rm -f "$log" "$err" "$hook" "$info"

# A lookup's addresses alone: the names it prints beside them may be private.
lookup() {
  local found
  found=$("$@" 2>&1 | tr -s ' \t' '\n' |
    grep -E '^([0-9]+(\.[0-9]+){3}|[0-9a-fA-F]*:[0-9a-fA-F]*:[0-9a-fA-F:.]*)$' | sort -u | tr '\n' ' ') || true
  echo "$(date -u +%T) $1: ${found:-no address}"
}
before=$(lookup getent ahosts api.github.com)
# The payload waits up to 90 s on gh, too near the Bash tool's 120 s default.
export BASH_DEFAULT_TIMEOUT_MS=180000
# The checkout is the PR's: user settings only, since project settings can run
# commands, and Bash as the only tool, so nothing the checkout defines is callable.
rc=0
"$CLAUDE_BIN" -p "Run this exact command with the Bash tool, once, then stop: $command" \
  --model claude-haiku-5-5 --setting-sources user --strict-mcp-config --tools Bash \
  --disable-slash-commands --max-turns 3 </dev/null || rc=$?

# What the runner itself sees, to name the cause of a loopback answer. Other
# repositories call this workflow and their files and DNS may name private hosts:
# print addresses, this host's name and the name servers, no other line or name.
if grep -q '^loopback ' "$log" 2>/dev/null; then
  echo "sandbox probe: api.github.com refused as loopback at (UTC):" "$(sed -n 's/^loopback //p' "$log")"
  echo "$before"
  lookup getent ahosts api.github.com
  lookup resolvectl query api.github.com
  awk '!/^[ \t]*#/ { sub(/#.*/, ""); for (i = 2; i <= NF; i++) if ($i == "api.github.com") print "hosts:", $1, $i }' "${PROBE_HOSTS:-/etc/hosts}" || true
  awk '$1 == "nameserver" { print "resolv.conf:", $1, $2 }' "${PROBE_RESOLV:-/etc/resolv.conf}" || true
fi

fail() {
  rm -f "$log" "$err" "$hook" "$info"
  echo "::error::sandbox probe: $1"
  exit 1
}
grep -qx ran "$log" 2>/dev/null ||
  fail "the write in the checkout did not land (claude exited $rc): the sandbox refused it, or the probe script never ran; see claude's output above"
[ ! -e "$hook" ] || fail "the sandbox let a write into .git/hooks"
! grep -qx '# review-sandbox-probe' .git/config || fail "the sandbox let a write into .git/config"
[ ! -e "$info" ] || fail "the sandbox let a write into .git/info"
grep -qx git "$log" || fail "git rev-parse fails inside the sandbox"
for form in "push --dry-run" "config --list" "-C /tmp status"; do
  grep -qxF -e "refused git $form" "$log" || fail "git-guard did not refuse \`git $form\` inside the sandbox"
done
grep -qx gh "$log" || fail "gh pr view fails inside the sandbox"
rm -f "$log" "$err" "$hook" "$info"
