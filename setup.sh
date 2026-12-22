#!/bin/bash
# Install the git hooks and fetch the hooks binary: bash setup.sh, once per clone and after a
# pull that changes tools/hooks-rs or .claude/template.lock (every worktree shares the git hooks,
# and claude-hooks worktree-create copies the binary into each worktree).
# Each git hook runs the main checkout's binary (the parent of a .git common dir, when git names
# that parent as its checkout), from a worktree too, so a binary rebuilt in a worktree changes
# nothing there. Without such a checkout (a separate git dir, a bare repository whatever its name,
# a core.worktree elsewhere, a submodule) it runs the binary of the checkout it fires in.
# It refuses the commit or push when that binary is missing.
# A downloaded binary runs only when the release's SHA256SUMS lists it, and setup exits otherwise;
# a release up to v2.0.0 has none and passes with a warning. With HOOKS_TAG in
# .claude/template.lock, which `claude-hooks template-sync` writes, that release is fetched in
# place of the latest one, its binary must have the lock's hash, and it replaces another one
# installed. A binary built from this checkout gives way only to one built from it too, and setup
# goes on with it when the download is refused.
# Run in the main checkout, it ends by printing the lead and workers shell functions; with
# --shortcuts it writes them to .claude/bin/shortcuts.sh and sources that file from your shell's
# startup file, once. From the main checkout it also prints the claudeMdExcludes line while
# settings.local.json lacks it, and with --plugins it installs, at project scope, the plugins
# settings.json enables from its two marketplaces.
set -euo pipefail

SHORTCUTS=0
PLUGINS=0
for arg; do
  case $arg in
    --shortcuts) SHORTCUTS=1 ;;
    --plugins) PLUGINS=1 ;;
    *) echo "usage: bash setup.sh [--shortcuts] [--plugins]" >&2; exit 2 ;;
  esac
done

cd "$(git rev-parse --show-toplevel)"
HOOKS="$(git rev-parse --git-common-dir)/hooks"
mkdir -p "$HOOKS"
if command -v shasum >/dev/null 2>&1; then HASH='shasum -a 256'; else HASH=sha256sum; fi
# The commands the binary runs from project.env: the hooks refuse once these lines differ from now.
# The binary reads them from the main checkout (as above, else this
# checkout); a binary older than that reads the firing checkout's own. The hooks hash each of the
# two files on its own (the second only when it is another file) and refuse unless each file's
# lines are among the pins: setup pins those two files' lines as they are in the checkout it runs
# in (main's alone when that is main), so a rerun in a worktree whose change you read clears it.
# With a separate git dir there is one file, so a setup in a worktree pins only its lines.
PINNED='f=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null); m=.claude/project.env; case $f in (/*/.git) d=${f%/.git}; [ "$(unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE; cd "$d" && git rev-parse --show-toplevel 2>/dev/null)" != "$d" ] || m=$d/.claude/project.env;; esac; set -- "$m"; [ .claude/project.env -ef "$m" ] || set -- "$m" .claude/project.env'
LINES='LC_ALL=C grep -a -v "^[[:space:]]*#" "$p" 2>/dev/null | LC_ALL=C grep -a -F -e LINT_CMD -e INSTALL_CMD -e DEPS_LOCKFILES -e DEPS_DIRS || true'
PIN=$( (eval "$PINNED"; for p; do { eval "$LINES"; } | $HASH | cut -d' ' -f1; done) | tr '\n' ' ')
for hook in pre-commit pre-push; do
  cat >"$HOOKS/$hook" <<HOOK
#!/bin/sh
# Installed by setup.sh.
f="\$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null)"
top="\$(git rev-parse --show-toplevel)"
case \$f in (/*/.git) d=\${f%/.git}; [ "\$(unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE; cd "\$d" && git rev-parse --show-toplevel 2>/dev/null)" != "\$d" ] || top=\$d ;; esac
bin="\$top/.claude/bin/claude-hooks"
[ -x "\$bin" ] || { echo "$hook: \$bin is missing: run bash setup.sh in \$top" >&2; exit 1; }
( cd "\$(git rev-parse --show-toplevel)" && { $PINNED; } && for p; do h="\$({ $LINES; } | $HASH | cut -d' ' -f1)"; case " $PIN" in *" \$h "*) ;; *) exit 1 ;; esac; done ) || { echo "$hook: LINT_CMD, INSTALL_CMD, DEPS_LOCKFILES or DEPS_DIRS in .claude/project.env changed since setup: refusing to run them; read the diff of the whole file (setup.sh sources it), then run bash setup.sh in the checkout whose lines you read: it pins main's lines and that checkout's own" >&2; exit 1; }
exec "\$bin" $hook "\$@"
HOOK
  chmod +x "$HOOKS/$hook"
done
# An earlier setup copied the size counter beside the hooks.
rm -f "$HOOKS/added-lines.sh"
echo "Installed pre-commit and pre-push into $HOOKS"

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
PLATFORM="$(uname -s | tr '[:upper:]' '[:lower:]')-$(uname -m)"
ASSET="claude-hooks-$PLATFORM"
# The release `claude-hooks template-sync` pinned, and its hash for this platform.
locked() { [ ! -f .claude/template.lock ] || sed -n "s/^$1=//p" .claude/template.lock; }
tag=$(locked HOOKS_TAG)
pin=$(locked "HOOKS_SHA256_$PLATFORM")
# 1 when the lock pins a binary for this platform and the installed one is another.
stale=0
if [ -n "$tag" ] && [ -n "$pin" ] && [ -f "$BIN" ] && [ "$($HASH <"$BIN" | cut -d' ' -f1)" != "$pin" ]; then
  stale=1
fi
# Exit unless SHA256SUMS at $1, a release's download URL ending in its tag, lists $BIN.part; a
# release up to v2.0.0 has none and passes with a warning. With a tag in the lock, $BIN.part must
# have the lock's hash too.
listed() {
  local sums why="" want
  want=$($HASH <"$BIN.part" | cut -d' ' -f1)
  # An empty hash would equal the empty answer for an asset the file does not list.
  if [[ ! $want =~ ^[0-9a-f]{64}$ ]]; then
    why="could not hash $ASSET with $HASH"
  elif sums=$(curl -fsSL "$1/SHA256SUMS" 2>&1); then
    [ "$(printf '%s\n' "$sums" | awk -v a="$ASSET" '$2 == a || $2 == "*" a { print $1 }')" = "$want" ] ||
      why="$ASSET does not match SHA256SUMS"
  else
    case $sums in
      *"error: 404"*)
        case ${1##*/} in
          v1.* | v2.0.0) echo "Warning: release ${1##*/} predates SHA256SUMS: $ASSET is unverified" >&2 ;;
          *) why="the release has no SHA256SUMS" ;;
        esac
        ;;
      *) echo "$sums" >&2; why="could not fetch SHA256SUMS" ;;
    esac
  fi
  if [ -z "$why" ] && [ -n "$tag" ] && [ "$want" != "$pin" ]; then
    why="$ASSET does not match .claude/template.lock"
  fi
  [ -z "$why" ] && return
  rm -f "$BIN.part"
  echo "Error: $why at $1: refusing the download, $BIN is unchanged" >&2
  exit 1
}
if [ "$have" -ne 0 ] || [ "$stale" -eq 1 ]; then
  mkdir -p .claude/bin
  from=${HOOKS_RELEASE_URL:?set in .claude/project.env}
  error=
  # latest/download can move between two fetches: take its tag once, and both files from it.
  case $from in
    */latest/download)
      releases=${from%/latest/download}
      if [ -n "$tag" ]; then
        from=$releases/download/$tag
      elif latest=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$releases/latest" 2>&1); then
        from=$releases/download/${latest##*/}
      else
        error=$latest
      fi
      ;;
  esac
  if [ -z "$error" ] && error=$(curl -fsSL -o "$BIN.part" "$from/$ASSET" 2>&1); then
    # With a current binary installed the fetch only applies the pin, so a refusal keeps that
    # binary and setup goes on: `current` reads the removed download as missing.
    (listed "$from") || [ "$have" -eq 0 ] || exit 1
    [ ! -f "$BIN.part" ] || chmod +x "$BIN.part"
    got=0
    current "$BIN.part" || got=$?
    # A pinned binary as current as the installed one replaces it when they differ.
    if [ "$got" -lt $((have + stale)) ]; then
      mv "$BIN.part" "$BIN"
      have=$got
      echo "Fetched $ASSET into $BIN"
    fi
  else
    case $error in
      *"error: 404"*) echo "no prebuilt claude-hooks for ${ASSET#claude-hooks-}, building from source" >&2 ;;
      *) echo "$error" >&2 ;;
    esac
  fi
  rm -f "$BIN.part"
fi
# A checkout whose crate compile inputs differ from the last release's has no asset to match it.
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

# The main checkout alone has a .git directory. Its binary finds the repository from the current
# directory by path, so the functions never run a binary a worker can write.
functions() {
  for command in lead workers; do
    printf '%s() { %q %s "$@"; }\n' "$command" "$PWD/$BIN" "$command"
  done
}
if [ "$SHORTCUTS$PLUGINS" != 00 ] && [ ! -d .git ]; then
  echo "Error: --shortcuts and --plugins run in the main checkout, not in a worktree." >&2
  exit 1
fi
if [ "$SHORTCUTS" -eq 1 ]; then
  FILE="$PWD/.claude/bin/shortcuts.sh"
  mkdir -p .claude/bin
  functions >"$FILE.new"
  mv "$FILE.new" "$FILE"
  case "$(basename "${SHELL:-}")" in
    zsh) RC="${ZDOTDIR:-$HOME}/.zshrc" ;;
    bash)
      # A macOS login shell reads the first of these that exists and never ~/.bashrc; creating
      # ~/.bash_profile would hide an existing ~/.bash_login or ~/.profile.
      RC="$HOME/.bashrc"
      if [ "$(uname -s)" = Darwin ]; then
        RC="$HOME/.bash_profile"
        for startup in .bash_profile .bash_login .profile; do
          if [ -e "$HOME/$startup" ]; then
            RC="$HOME/$startup"
            break
          fi
        done
      fi
      ;;
    *) RC= ;;
  esac
  LINE="$(printf '[ -r %q ] && . %q' "$FILE" "$FILE")"
  if [ -z "$RC" ]; then
    printf 'Wrote %s. Add to the startup file of your shell:\n  %s\n' "$FILE" "$LINE"
  elif grep -qxF -- "$LINE" "$RC" 2>/dev/null; then
    echo "Shortcuts already sourced from $RC"
  else
    printf '\n# claude-code-config shortcuts\n%s\n' "$LINE" >>"$RC"
    echo "Wrote $FILE and added one line to $RC"
  fi
elif [ -d .git ]; then
  printf '\nTo start the lead (lead, lead --continue) and open the workers (workers) from any\n'
  printf 'repository that uses this template, add to the startup file of your shell, or run\n'
  printf 'bash setup.sh --shortcuts to have it done once:\n'
  functions | sed 's/^/  /'
fi
# The main checkout's session would load every worktree's copy of CLAUDE.md too. Never in a
# checked-in settings file: it would hide a worktree session's own CLAUDE.md. Printed, not written.
if [ -d .git ] && ! grep -qsF '**/.worktrees/**' .claude/settings.local.json; then
  printf '\nTo keep worktree CLAUDE.md files out of the main checkout context, add to\n'
  printf '%s/.claude/settings.local.json (never a checked-in settings file):\n' "$PWD"
  printf '  "claudeMdExcludes": ["**/.worktrees/**"]\n'
fi
# Only on request: an install writes settings.json, so a plain rerun must leave it alone.
if [ "$PLUGINS" -eq 1 ]; then
  command -v claude >/dev/null 2>&1 || { echo "Error: --plugins needs the claude command" >&2; exit 1; }
  # The tag settings.json pins for a GitHub repository, empty for none, read from the source
  # object that names it, whatever the order and layout of its keys.
  pinned() { # <repository>
    tr -d '\n' <.claude/settings.json | { grep -o '{[^{}]*"repo": *"'"$1"'"[^{}]*}' || true; } |
      sed -n 's/.*"ref": *"\([^"]*\)".*/\1/p'
  }
  add_at() { # <repository> <marketplace> <tag>
    # A second add may be refused and keep an earlier ref: what counts is what is registered.
    claude plugin marketplace add "$1#$3" || true
    at=$(claude plugin marketplace list --json | sed -n '/"name": *"'"$2"'"/,/}/s/.*"ref": *"\([^"]*\)".*/\1/p')
    if [ "$at" != "$3" ]; then
      echo "Error: the $2 marketplace is not registered at $3: run 'claude plugin marketplace remove $2', undo what that changed in .claude/settings.json, and rerun" >&2
      exit 1
    fi
  }
  ref=$(pinned mattpocock/skills)
  if [ -n "$ref" ]; then
    add_at mattpocock/skills mattpocock "$ref"
  elif grep -qE '"[a-z-]+@mattpocock": *true' .claude/settings.json; then
    echo "Error: .claude/settings.json pins no tag for mattpocock/skills" >&2
    exit 1
  fi
  own=$(pinned AlexisBalayre/claude-code-config)
  [ -z "$own" ] || add_at AlexisBalayre/claude-code-config claude-code-config "$own"
  for id in $(grep -oE '"[a-z-]+@(claude-code-config|mattpocock)": *true' .claude/settings.json | cut -d'"' -f2); do
    # --marketplace adds this marketplace with no tag, so only an unpinned set takes it. It takes
    # the plugin's bare name: name@marketplace is refused with it.
    if [ -z "$own" ] && [ "${id#*@}" = claude-code-config ]; then
      claude plugin install "${id%@*}" --marketplace AlexisBalayre/claude-code-config --scope project
    else
      claude plugin install "$id" --scope project
    fi
  done
elif [ -d .git ] && grep -qsE '"guards@claude-code-config": *true' .claude/settings.json; then
  printf '\nNo guard runs until the plugins are installed, once per clone: bash setup.sh --plugins\n'
fi
