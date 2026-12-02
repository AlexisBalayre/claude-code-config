# `frozen-paths`

Fires on: `PreToolUse(Edit\|Write\|NotebookEdit)`

In a session that sets `$AGENT_FROZEN_ALLOW`, blocks an edit to a path matching `FROZEN_PATHS_REGEX` unless that file holds a `<branch> <path>` line for it. Off when either is unset.
