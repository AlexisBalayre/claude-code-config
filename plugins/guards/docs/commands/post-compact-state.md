# `post-compact-state`

Fires on: `SessionStart(compact)`

After compaction, re-injects live state read fresh: the session's directory, the project checkout's branch, the other worktrees (path and branch), the open PRs and whether the CI review covers their head. A `gh pr list` that fails is said in the block, so it does not read as no open PR.
It never runs `git status`, which would run commands another session can plant in git config.
