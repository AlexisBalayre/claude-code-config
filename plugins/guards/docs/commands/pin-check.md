# `pin-check`

Fires on: `SessionStart`. With no `.claude/bin/claude-hooks.tag`, the hook skips it in a linked worktree, which gets the binary without its tag, and in a project that holds `tools/hooks-rs`, where `setup.sh` writes none. So a worktree whose binary lags the main checkout's is not told: the warning comes from the main checkout.

Usage: `claude-hooks pin-check <PIN file>`

Warns on stderr when `.claude/bin/claude-hooks.tag` (written by the guards plugin's `scripts/claude-hooks-setup`) differs from the tag in the given `PIN` file, or when the binary, the tag file or the `PIN` file is missing or is not a single line, and points at the setup script. Silent when they match. Exits 1 on a problem, as `source-check` does (the hook shows the warning and does not block), 0 when they match, and 2 for a missing argument.
