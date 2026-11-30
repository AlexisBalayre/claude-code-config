#!/usr/bin/env bash
# Hand-run cases for scripts/setup.sh: `bash tests/scripts/setup.test.sh`.
# Each case runs the script in a throwaway repo with a fake curl and a fake cargo, so nothing is
# downloaded or built.

set -uo pipefail

SCRIPTS=$(cd "$(dirname "$0")/../../scripts" && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/setup.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
failures=0

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

# A fake binary prints its tag and exits a code for `source-check`, so a case can tell which copy
# setup.sh kept: 0 is built from the checkout, 1 from other sources, 2 predates the subcommand.
fake_binary() {
  printf '#!/bin/sh\necho %s\nexit %s\n' "$1" "$2" >"$3"
  chmod +x "$3"
}

# The fake curl logs the URL, its last argument, then fails or writes a binary exiting $FAKE_CURL.
mkdir -p "$T/bin"
cat >"$T/bin/curl" <<'FAKE'
#!/bin/sh
for url; do :; done
echo "$url" >>"$T/curl.log"
[ "$FAKE_CURL" = fail ] && exit 22
while [ "$1" != -o ]; do shift; done
printf '#!/bin/sh\necho fetched\nexit %s\n' "$FAKE_CURL" >"$2"
FAKE
# The fake cargo fails, or leaves a current binary where cargo would: a build in the target dir,
# an install in the root's bin.
cat >"$T/bin/cargo" <<'FAKE'
#!/bin/sh
[ "$FAKE_CARGO" = ok ] || exit 101
case $1 in
  build) out=${CARGO_TARGET_DIR:-target}/release ;;
  install) while [ "$1" != --root ]; do shift; done; out=$2/bin ;;
esac
mkdir -p "$out"
printf '#!/bin/sh\necho built\n' >"$out/claude-hooks"
chmod +x "$out/claude-hooks"
FAKE
chmod +x "$T/bin/curl" "$T/bin/cargo"
export PATH="$T/bin:$PATH" T

# Run setup.sh in a fresh repo with a crate dir. $1 is fail or the fetched binary's exit code,
# $2 is ok or fail for cargo, and a third argument seeds a binary exiting that code.
run() {
  rm -rf "$T/repo" "$T/curl.log"
  git init -q "$T/repo"
  mkdir -p "$T/repo/scripts" "$T/repo/.claude" "$T/repo/tools/hooks-rs"
  cp "$SCRIPTS/setup.sh" "$T/repo/scripts/"
  echo 'HOOKS_RELEASE_URL=https://releases.example/download' >"$T/repo/.claude/project.env"
  if [ -n "${3:-}" ]; then
    mkdir -p "$T/repo/.claude/bin"
    fake_binary seeded "$3" "$T/repo/.claude/bin/claude-hooks"
  fi
  (cd "$T/repo" && FAKE_CURL=$1 FAKE_CARGO=$2 bash scripts/setup.sh) >"$T/out" 2>&1
}

fail() {
  echo "FAIL $1"
  sed 's/^/    /' "$T/out"
  failures=$((failures + 1))
}

kept() {
  [ "$("$T/repo/.claude/bin/claude-hooks" 2>/dev/null)" = "$1" ]
}

run fail fail 0
if [ "$?" -ne 0 ] || [ -e "$T/curl.log" ]; then
  fail "a binary built from the checkout was fetched again"
fi

asset="claude-hooks-$(uname -s | tr '[:upper:]' '[:lower:]')-$(uname -m)"
run 0 fail
if [ "$?" -ne 0 ] || ! kept fetched; then
  fail "a successful fetch left no fetched binary"
elif [ "$(cat "$T/curl.log")" != "https://releases.example/download/$asset" ]; then
  fail "fetched $(cat "$T/curl.log"), want the release URL with $asset"
fi

run 0 fail 1
if [ "$?" -ne 0 ] || ! kept fetched; then
  fail "a binary built from other sources was not replaced by a matching release"
fi

run 0 fail 2
if [ "$?" -ne 0 ] || ! kept fetched; then
  fail "a binary without source-check was not replaced by a matching release"
fi

run 1 fail 1
if [ "$?" -ne 0 ] || ! kept seeded || ! grep -q 'other sources' "$T/out"; then
  fail "a stale binary with no match to fetch or build was not kept with a warning"
fi

run 1 ok 1
if [ "$?" -ne 0 ] || ! kept built; then
  fail "a stale binary with no matching release was not rebuilt with cargo"
fi

CARGO_TARGET_DIR="$T/shared-target" run 1 ok 1
if [ "$?" -ne 0 ] || ! kept built; then
  fail "a cargo build into a shared target dir was not installed"
fi

run 1 fail
if [ "$?" -ne 0 ] || ! kept fetched || ! grep -q 'other sources' "$T/out"; then
  fail "a stale release with no binary and no cargo was not kept with a warning"
fi

run 2 fail 1
if [ "$?" -ne 0 ] || ! kept seeded; then
  fail "a release without source-check replaced a stale binary that has it"
fi

run fail fail
if [ "$?" -eq 0 ] || ! grep -q 'cargo install' "$T/out"; then
  fail "a failed fetch and build did not exit non-zero with the cargo install line"
elif [ -e "$T/repo/.claude/bin/claude-hooks" ]; then
  fail "a failed fetch and build left a binary behind"
fi

# The installed hooks run the binary of the checkout they fire in. This one logs its arguments, and
# the ref lines of a push, then refuses, which must stop the commit or push.
run fail fail 0
cat >"$T/repo/.claude/bin/claude-hooks" <<'FAKE'
#!/bin/sh
{ echo "$@"; [ "$1" = pre-push ] && cat; } >>"$T/hooks.log"
exit 1
FAKE
git init -q --bare "$T/remote.git"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
in_repo() { git -C "$T/repo" "$@" >"$T/out" 2>&1; }
rm -f "$T/hooks.log"
if in_repo commit --allow-empty -qm a || [ "$(cat "$T/hooks.log")" != pre-commit ]; then
  fail "a commit did not stop at claude-hooks pre-commit"
fi
in_repo commit --allow-empty --no-verify -qm a
rm -f "$T/hooks.log"
if in_repo push -q "$T/remote.git" HEAD:refs/heads/x; then
  fail "a push the binary refused went through"
elif ! grep -q "^pre-push $T/remote.git" "$T/hooks.log" || ! grep -q ' refs/heads/x ' "$T/hooks.log"; then
  fail "claude-hooks pre-push did not get git's arguments and ref lines"
fi

in_repo worktree add -q "$T/linked"
if git -C "$T/linked" commit --allow-empty -qm a >"$T/out" 2>&1 ||
  ! grep -q 'linked/.claude/bin/claude-hooks is missing: run bash scripts/setup.sh' "$T/out"; then
  fail "a checkout without the binary did not refuse the commit with the setup hint"
fi

# The printed functions run the main checkout's binary from anywhere, here a path a shell must
# quote, and a worktree prints none that would run its own.
mv "$T/repo" "$T/it's a repo"
main="$T/it's a repo"
printf '#!/bin/sh\n[ "$1" = source-check ] && exit 0\necho "main $*"\n' >"$main/.claude/bin/claude-hooks"
(cd "$main" && bash scripts/setup.sh) >"$T/out" 2>&1
functions=$(grep '() {' "$T/out")
for shell in bash zsh; do
  command -v "$shell" >/dev/null || continue
  got=$(cd "$T" && "$shell" -c "$functions
lead --continue 'a b'; workers" 2>&1)
  if [ "$got" != 'main lead --continue a b
main workers' ]; then
    fail "the printed functions, run by $shell, gave: $got"
  fi
done
mv "$main" "$T/repo"
in_repo worktree repair "$T/linked"
mkdir -p "$T/linked/scripts" "$T/linked/.claude/bin"
cp "$SCRIPTS/setup.sh" "$T/linked/scripts/"
fake_binary linked 0 "$T/linked/.claude/bin/claude-hooks"
if ! (cd "$T/linked" && bash scripts/setup.sh) >"$T/out" 2>&1 || grep -q '() {' "$T/out"; then
  fail "setup.sh in a worktree printed functions, or failed"
fi

echo stale >"$T/repo/.git/hooks/added-lines.sh"
(cd "$T/repo" && bash scripts/setup.sh) >"$T/out" 2>&1
if [ -e "$T/repo/.git/hooks/added-lines.sh" ]; then
  fail "the size counter an earlier setup installed was left behind"
fi

if [ "$failures" -gt 0 ]; then
  echo "$failures case(s) failed"
  exit 1
fi
echo "setup: all cases pass"
