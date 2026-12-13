#!/usr/bin/env bash
# Takes the pinned binary's place, for the review and its probe, so that the
# session and every shell under it, the reviewers' included, find git-guard/git
# before the real git. The action's own git calls do not pass through here.
# GH_REPO spares gh the `git remote` and `git config` it would find the repo with.
# Env: CLAUDE_PINNED, GITHUB_REPOSITORY. Args: claude's.
set -euo pipefail

guard=$(cd "$(dirname "${BASH_SOURCE[0]}")/git-guard" && pwd -P)
export PATH="$guard:$PATH" GH_REPO="$GITHUB_REPOSITORY"
exec "$CLAUDE_PINNED" "$@"
