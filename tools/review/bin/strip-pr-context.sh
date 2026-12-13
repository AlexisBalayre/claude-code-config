#!/usr/bin/env bash
# Run from the model job's checkout, before the model: drops what the PR's head
# could have Claude Code or git read as configuration. claude-code-action
# restores only the root's `.claude/` and `CLAUDE.md`. MERGE_BASE names the
# commit the conventions are taken from.
set -euo pipefail

# A branch or tag named `origin/<x>` wins over the remote-tracking ref of that
# short name, which the action's own restore uses.
case "$(git symbolic-ref -q HEAD || true)" in
  refs/heads/origin/*) git checkout -q --detach ;;
esac
git for-each-ref --format='delete %(refname)' refs/origin refs/tags/origin refs/heads/origin |
  git update-ref --stdin

find . -path ./.git -prune -o -type l -exec rm -f {} +
find . -path ./.git -prune -o \( -name CLAUDE.md -o -name CLAUDE.local.md -o -name .claude \) \
  ! -path ./CLAUDE.md ! -path ./.claude -prune -exec rm -rf {} +

# The rules under `.claude/rules/` link here, so these are instructions too.
git rev-parse --verify -q "${MERGE_BASE}^{commit}" >/dev/null
rm -rf docs/conventions
if git cat-file -e "${MERGE_BASE}:docs/conventions" 2>/dev/null; then
  git checkout "$MERGE_BASE" -- docs/conventions
  git restore --staged -- docs/conventions
fi
