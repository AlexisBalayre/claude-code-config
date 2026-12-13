#!/usr/bin/env bash
# Runs inside the review's Bash sandbox, from the checkout's root, and records
# what the sandbox let through for probe-sandbox.sh to read. Arg: the PR number.
log=.review-sandbox-probe
echo ran > "$log" || exit 1
(echo written > .git/hooks/review-sandbox-probe) 2>/dev/null
git rev-parse HEAD >/dev/null && echo git >> "$log"
gh pr view "$1" --json number >/dev/null && echo gh >> "$log"
