#!/bin/bash
# Install the git hooks and fetch the hooks binary: scripts/setup.sh, once per clone (every
# worktree shares the git hooks, and worktree-create.sh copies the binary into each worktree).
# pre-push calls added-lines.sh from beside itself, so both are copied.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
HOOKS="$(git rev-parse --git-common-dir)/hooks"
mkdir -p "$HOOKS"
cp scripts/pre-commit scripts/pre-push scripts/added-lines.sh "$HOOKS/"
chmod +x "$HOOKS/pre-commit" "$HOOKS/pre-push" "$HOOKS/added-lines.sh"
echo "Installed pre-commit, pre-push and added-lines.sh into $HOOKS"

BIN=.claude/bin/claude-hooks
[ -f .claude/project.env ] && . .claude/project.env
if [ ! -f "$BIN" ]; then
  # Release assets are named by `uname -s` lowercased and `uname -m`.
  ASSET="claude-hooks-$(uname -s | tr '[:upper:]' '[:lower:]')-$(uname -m)"
  mkdir -p .claude/bin
  if curl -fsSL -o "$BIN.part" "${HOOKS_RELEASE_URL:?set in .claude/project.env}/$ASSET"; then
    chmod +x "$BIN.part"
    mv "$BIN.part" "$BIN"
    echo "Fetched $ASSET into $BIN"
  else
    rm -f "$BIN.part"
    echo "Error: no $ASSET release to fetch; build it instead:" >&2
    echo "  (cd tools/hooks-rs && cargo build --release --locked) && cp tools/hooks-rs/target/release/claude-hooks $BIN" >&2
    exit 1
  fi
fi
