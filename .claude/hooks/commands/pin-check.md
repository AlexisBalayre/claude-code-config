# `pin-check`

Fires on: not wired yet; the guards plugin names it under `SessionStart` once its pin moves to a release that ships it

Usage: `claude-hooks pin-check <PIN file>`

Warns on stderr when `.claude/bin/claude-hooks.tag` (written by the guards plugin's `scripts/claude-hooks-setup`) differs from the tag in the given `PIN` file, or when the binary, the tag file or the `PIN` file is missing or is not a single line, and points at the setup script. Silent when they match. Always exits 0 (2 only for a missing argument).
