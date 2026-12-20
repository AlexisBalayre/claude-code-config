#!/usr/bin/env bash
# Merge the upstream template's main into this repository on a new branch and open a draft PR.
# Run it from your own terminal, on a clean checkout (see docs/how-to/upstream-sync.md):
#   scripts/upstream-sync.sh [upstream-remote-or-url]    # default: the remote "upstream"
# GIT_TRUNK names this repository's trunk (default main).
set -euo pipefail

upstream=${1:-upstream}
trunk=${GIT_TRUNK:-main}
die() { echo "ERROR: $1" >&2; exit 1; }

[ -z "$(git status --porcelain)" ] || die "the working tree is not clean."
git fetch --quiet origin "$trunk"
git fetch --quiet "$upstream" main
git merge-base "origin/$trunk" FETCH_HEAD >/dev/null ||
  die "$upstream shares no history with this repository: use claude-hooks template-sync."
if git merge-base --is-ancestor FETCH_HEAD "origin/$trunk"; then
  echo "Already up to date with $upstream."
  exit 0
fi

sha=$(git rev-parse --short FETCH_HEAD)
branch=chore/upstream-sync-$sha
title="chore: merge upstream main at $sha"
git checkout -q -b "$branch" "origin/$trunk"
if ! git merge --no-ff -m "$title" FETCH_HEAD; then
  die "resolve the conflicts and run git commit; then run .claude/bin/claude-hooks verify, git push -u origin $branch and gh pr create --draft."
fi
# The pre-push hook refuses a tree that has no green verify record.
[ ! -x .claude/bin/claude-hooks ] || .claude/bin/claude-hooks verify
git push -q -u origin "$branch"
gh pr create --draft --base "$trunk" --title "$title" \
  --body "Merges upstream main at $sha. Merge this PR with a merge commit, not a squash: a squash drops upstream's history, and the next sync conflicts on every file again."
