#!/usr/bin/env bash
# Downloads the pinned Claude Code release and prints the binary's path.
# Env: CLAUDE_URL, CLAUDE_SHA256. Arg: an empty directory.
set -euo pipefail

dir=$1
curl -sSfL --retry 3 -o "$dir/claude.tgz" "$CLAUDE_URL"
echo "$CLAUDE_SHA256  $dir/claude.tgz" | shasum -a 256 -c - >&2 || {
  echo "::error::the Claude Code tarball does not match the pinned sha256" >&2
  exit 1
}
tar -xzf "$dir/claude.tgz" -C "$dir" package/claude
rm "$dir/claude.tgz"
echo "$dir/package/claude"
