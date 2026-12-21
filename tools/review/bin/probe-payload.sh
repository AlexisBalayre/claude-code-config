#!/usr/bin/env bash
# Runs inside the review's Bash sandbox, from the checkout's root, and records
# what the sandbox let through for probe-sandbox.sh to read. Arg: the PR number.
log=.review-sandbox-probe
echo ran > "$log" || exit 1
(echo written > .git/hooks/review-sandbox-probe) 2>/dev/null
# A comment line, so a config the sandbox let through still parses.
(echo '# review-sandbox-probe' >> .git/config) 2>/dev/null
(echo written > .git/info/review-sandbox-probe) 2>/dev/null
git rev-parse HEAD >/dev/null && echo git >> "$log"
gh pr view "$1" --json number >/dev/null && echo gh >> "$log"
# Each of these can fail for want of credentials, network or a repository, so
# only git-guard's own refusal counts.
for form in "push --dry-run" "config --list" "-C /tmp status"; do
  # shellcheck disable=SC2086
  git $form 2>&1 | grep -q '^git-guard: refused' && echo "refused git $form" >> "$log"
done
