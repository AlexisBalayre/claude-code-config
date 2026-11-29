#!/bin/bash
# Create an isolated worktree for a feature, on its own branch, with deps installed.
#   scripts/worktree-create.sh <name>   ->  .worktrees/<name> on branch <prefix>/<name>
# Branch prefix and install command come from .claude/project.env.
set -euo pipefail

ROOT=$(git rev-parse --show-toplevel)
cd "$ROOT"

[ -f .claude/project.env ] && . .claude/project.env
PREFIX="${WORKTREE_BRANCH_PREFIX:-feature}"

NAME="${1:?Usage: scripts/worktree-create.sh <name>}"
case "$NAME" in
  ''|-*|*/*|*..*|*[!A-Za-z0-9._-]*)
    echo "Error: invalid worktree name '$NAME' (letters, digits, . _ - only; no leading dash)." >&2
    exit 1 ;;
esac
WORKTREE_DIR=".worktrees/$NAME"
BRANCH="$PREFIX/$NAME"

if [ -d "$WORKTREE_DIR" ]; then
  echo "Error: Worktree '$WORKTREE_DIR' already exists." >&2
  exit 1
fi

# .claude/bin is ignored, so a new worktree has no binary, and every hook its session runs calls it.
BIN=.claude/bin/claude-hooks
if [ ! -f "$BIN" ]; then
  echo "Error: no $BIN to copy into the worktree; \`bash scripts/setup.sh\` fetches it." >&2
  exit 1
fi

mkdir -p .worktrees
# From origin's trunk, not the checkout's HEAD, which may be stale or on another branch. By its
# full name: a bare origin/<trunk> resolves to a local branch or tag of that name first.
# --no-track: a branch tracking the trunk would aim a bare `git push` at it.
TRUNK="${GIT_TRUNK:-main}"
git fetch --quiet origin "$TRUNK"
git worktree add --no-track "$WORKTREE_DIR" -b "$BRANCH" "refs/remotes/origin/$TRUNK"
mkdir -p "$WORKTREE_DIR/.claude/bin"
cp -p "$BIN" "$WORKTREE_DIR/$BIN"

# Fresh worktrees start without installed dependencies.
if [ -n "${INSTALL_CMD:-}" ]; then
  (cd "$WORKTREE_DIR" && bash -c "$INSTALL_CMD")
fi

echo ""
echo "Worktree created:"
echo "  Directory: $WORKTREE_DIR"
echo "  Branch:    $BRANCH"
echo ""
echo "cd $WORKTREE_DIR"
