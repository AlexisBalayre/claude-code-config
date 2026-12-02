# `validate-file-naming`

Fires on: `PreToolUse(Write)`

Blocks new files under `FILE_NAMING_SCOPE_REGEX` whose name doesn't match `FILE_NAMING_REGEX`, showing `FILE_NAMING_HINT`.
Overwrites of existing files and paths outside `$CLAUDE_PROJECT_DIR` pass, so legacy names and sibling repos are not held to the pattern.
