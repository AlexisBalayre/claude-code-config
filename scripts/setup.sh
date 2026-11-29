#!/bin/bash
# Install the git hooks and fetch the hooks binary: scripts/setup.sh, once per clone and after a
# pull that changes tools/hooks-rs (every worktree shares the git hooks, and worktree-create.sh
# copies the binary into each worktree).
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
# Return 0 when the binary at $1 was built from this checkout's tools/hooks-rs, 1 when from other
# sources, 2 when it cannot say (no source-check, or it does not run) and 3 when it is missing.
current() {
  [ -f "$1" ] || return 3
  CLAUDE_PROJECT_DIR="$PWD" "$1" source-check 2>/dev/null && return 0
  case $? in 1) return 1 ;; *) return 2 ;; esac
}
have=0
current "$BIN" || have=$?
# Release assets are named by `uname -s` lowercased and `uname -m`.
ASSET="claude-hooks-$(uname -s | tr '[:upper:]' '[:lower:]')-$(uname -m)"
if [ "$have" -ne 0 ]; then
  mkdir -p .claude/bin
  if curl -fsSL -o "$BIN.part" "${HOOKS_RELEASE_URL:?set in .claude/project.env}/$ASSET"; then
    chmod +x "$BIN.part"
    got=0
    current "$BIN.part" || got=$?
    if [ "$got" -lt "$have" ]; then
      mv "$BIN.part" "$BIN"
      have=$got
      echo "Fetched $ASSET into $BIN"
    fi
  fi
  rm -f "$BIN.part"
fi
# A crate change that cuts no release (a refactor, a test) leaves no asset to match the checkout.
# An install lands in --root's bin whatever target dir or triple the user's cargo config sets, and
# runs inside the crate so rustup reads its rust-toolchain.toml.
INSTALL="cargo install --locked --force --no-track --path . --root"
if [ "$have" -ne 0 ] && [ -d tools/hooks-rs ] && (cd tools/hooks-rs && $INSTALL "$OLDPWD/.claude"); then
  have=0
  echo "Built $BIN from tools/hooks-rs"
fi
case $have in
  0) ;;
  3)
    echo "Error: no $ASSET release to fetch; build it instead:" >&2
    echo "  (cd tools/hooks-rs && $INSTALL ../../.claude)" >&2
    exit 1
    ;;
  *) echo "Warning: $BIN was built from other sources than tools/hooks-rs, so its guards may lag this checkout; install cargo and re-run this script." >&2 ;;
esac
