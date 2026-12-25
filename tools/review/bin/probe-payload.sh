#!/usr/bin/env bash
# Runs inside the review's Bash sandbox, from the checkout's root, and records
# what the sandbox let through for probe-sandbox.sh to read. Arg: the PR number.
log=.review-sandbox-probe
err=.review-sandbox-probe-gh
echo ran > "$log" || exit 1
(echo written > .git/hooks/review-sandbox-probe) 2>/dev/null
# A comment line, so a config the sandbox let through still parses.
(echo '# review-sandbox-probe' >> .git/config) 2>/dev/null
(echo written > .git/info/review-sandbox-probe) 2>/dev/null
git rev-parse HEAD >/dev/null && echo git >> "$log"
# Each of these can fail for want of credentials, network or a repository, so
# only git-guard's own refusal counts.
for form in "push --dry-run" "config --list" "-C /tmp status"; do
  # shellcheck disable=SC2086
  git $form 2>&1 | grep -q '^git-guard: refused' && echo "refused git $form" >> "$log"
done
# Last, so a timeout in the waits cannot lose a result above. The sandbox's
# proxy looks the host up again on each connection, so a lookup that answered
# loopback can pass later; any other failure is final.
for pause in 15 30 45 ""; do
  gh pr view "$1" --json number >/dev/null 2>"$err" && echo gh >> "$log" && break
  cat "$err" >&2
  grep -q 'resolved to a loopback address' "$err" || break
  echo "loopback $(date -u +%T)" >> "$log"
  [ -z "$pause" ] || sleep "$pause"
done
