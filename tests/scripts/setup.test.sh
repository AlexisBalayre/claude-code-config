#!/usr/bin/env bash
# Hand-run cases for scripts/setup.sh: `bash tests/scripts/setup.test.sh`.
# Each case runs the script in a throwaway repo with a fake curl, so nothing is downloaded.

set -uo pipefail

SCRIPTS=$(cd "$(dirname "$0")/../../scripts" && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/setup.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
failures=0

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

# The fake logs the URL, its last argument, then fails or writes the -o file as FAKE_CURL says.
mkdir -p "$T/bin"
cat >"$T/bin/curl" <<'FAKE'
#!/bin/sh
for url; do :; done
echo "$url" >>"$T/curl.log"
[ "$FAKE_CURL" = ok ] || exit 22
while [ "$1" != -o ]; do shift; done
printf 'fetched\n' >"$2"
FAKE
chmod +x "$T/bin/curl"
export PATH="$T/bin:$PATH" T

# Run setup.sh in a fresh repo; $1 is ok or fail for the fake, and a second argument pre-seeds
# the binary.
run() {
  rm -rf "$T/repo" "$T/curl.log"
  git init -q "$T/repo"
  mkdir -p "$T/repo/scripts" "$T/repo/.claude"
  cp "$SCRIPTS"/{setup.sh,pre-commit,pre-push,added-lines.sh} "$T/repo/scripts/"
  echo 'HOOKS_RELEASE_URL=https://releases.example/download' >"$T/repo/.claude/project.env"
  if [ -n "${2:-}" ]; then
    mkdir -p "$T/repo/.claude/bin" && echo seeded >"$T/repo/.claude/bin/claude-hooks"
  fi
  (cd "$T/repo" && FAKE_CURL=$1 bash scripts/setup.sh) >"$T/out" 2>&1
}

fail() {
  echo "FAIL $1"
  sed 's/^/    /' "$T/out"
  failures=$((failures + 1))
}

run fail seeded
if [ "$?" -ne 0 ] || [ -e "$T/curl.log" ]; then
  fail "a present binary was fetched again"
fi

asset="claude-hooks-$(uname -s | tr '[:upper:]' '[:lower:]')-$(uname -m)"
run ok
if [ "$?" -ne 0 ] || [ ! -x "$T/repo/.claude/bin/claude-hooks" ]; then
  fail "a successful fetch left no executable binary"
elif [ "$(cat "$T/curl.log")" != "https://releases.example/download/$asset" ]; then
  fail "fetched $(cat "$T/curl.log"), want the release URL with $asset"
fi

run fail
if [ "$?" -eq 0 ] || ! grep -q 'cargo build' "$T/out"; then
  fail "a failed fetch did not exit non-zero with the cargo build line"
elif [ -e "$T/repo/.claude/bin/claude-hooks" ]; then
  fail "a failed fetch left a binary behind"
fi

if [ "$failures" -gt 0 ]; then
  echo "$failures case(s) failed"
  exit 1
fi
echo "setup: all cases pass"
