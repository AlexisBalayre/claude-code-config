# `git-safety`

Fires on: `PreToolUse(Bash)`

Blocks `rm -rf`, `DROP TABLE`, `git push --force`, `git reset --hard`, `checkout -b` on the trunk, and pushes to the trunk.
Trunk name from `GIT_TRUNK` (default `main`).
