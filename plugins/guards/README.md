# guards

The session hooks of the claude-code-config template, for other repositories. This repository keeps its own in `.claude/settings.json` and does not enable the plugin: it builds the binary from its own source, and both would run each hook twice.

Install with `--scope project` only: `claude plugin install guards@claude-code-config --marketplace AlexisBalayre/claude-code-config --scope project`. The hooks run `.claude/bin/claude-hooks` in the project. The release the plugin runs is the tag in `PIN`; a hook that blocks (git, push, frozen and generated paths, file names) blocks every call until the binary is there, so install the binary before you rely on it.

| Hook | Event | Does |
| --- | --- | --- |
| `quality-checks`, `convention-spot-check` | Stop | Runs the project's checks and flags code that breaks its conventions |
| `comment-pruner` | Stop | Asks for a dispatch of `guards:comment-pruner` when the session added comments |
| `git-safety`, `push-gate` | PreToolUse, Bash | Refuse destructive git and an unchecked push |
| `frozen-paths`, `protect-generated`, `validate-file-naming` | PreToolUse, edits | Refuse writes to frozen and generated paths and to badly named files |
| `tool-result-size` | PostToolUse | Warns about a large tool result |
| `source-check`, `post-compact-state` | SessionStart | Checks the binary against its source and restores state after a compact |

`guards:comment-pruner` is the agent that Stop hook names.

## What a plugin cannot carry

These stay with the adopter: the git `pre-commit` and `pre-push` hooks, `.github/workflows/`, permissions, the sandbox, `env`, `statusLine`, `.claude/project.env`, `docs/conventions/` and `.claude/rules/`.

With auto-update on, new hook code from `main` runs on your machine. Pin the marketplace with `#<tag>` to review first, or leave auto-update off.
