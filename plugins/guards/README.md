# guards

The session hooks of the claude-code-config template, for other repositories. This repository keeps its own in `.claude/settings.json` and does not enable the plugin: it builds the binary from its own source, and both would run each hook twice.

Install with `--scope project` only: `claude plugin install guards@claude-code-config --marketplace AlexisBalayre/claude-code-config --scope project`. The hooks run `.claude/bin/claude-hooks` in the project, and the release the plugin runs is the tag in `PIN`. Until the binary is there, the hooks that block (git, push, frozen and generated paths, file names) refuse every call, so install the binary first. This release has no install step yet. A new hook subcommand works in a project only once a release ships it and `PIN` moves to that release.

| Hook | Event | Does |
| --- | --- | --- |
| `quality-checks`, `convention-spot-check` | Stop | Runs the project's checks and flags code that breaks its conventions |
| `comment-pruner` | Stop | Reports comments the session added |
| `git-safety`, `push-gate` | PreToolUse, Bash | Refuse destructive git and an unchecked push |
| `frozen-paths`, `protect-generated`, `validate-file-naming` | PreToolUse, edits | Refuse writes to frozen and generated paths and to badly named files |
| `tool-result-size` | PostToolUse | Warns about a large tool result |
| `source-check`, `post-compact-state` | SessionStart | Checks the binary against its source and restores state after a compact |

The agent is `guards:comment-pruner`. The pinned release's hook still prints the bare name `comment-pruner`, which does not resolve to a plugin agent; dispatch `guards:comment-pruner` yourself until a later pin prints it.

The worker templates (`worker-prompt.md`, `worker-settings.json`, `workers.tmux.conf`) are built into the binary, so `worker-launch` works in a project with no `.claude/worker/`. A project that has its own copy of one of them keeps using it.

## What a plugin cannot carry

These stay with the adopter: the git `pre-commit` and `pre-push` hooks, `.github/workflows/`, permissions, the sandbox, `env`, `statusLine`, `.claude/project.env`, `docs/conventions/` and `.claude/rules/`.

## Trust

The hooks run `.claude/bin/claude-hooks` from the project, outside the sandbox. Whoever can write that file controls what runs:

- Keep the binary out of git, and deny writes to `.claude/bin` both in your sandbox settings and with an `Edit(/.claude/bin/**)` rule in `permissions.deny` (the Edit and Write tools ignore the sandbox), so a session cannot replace it.
- Install at project scope. At user scope, every repository you open runs its own `.claude/bin/claude-hooks`, including one that commits it.
- With auto-update on, new hook code from `main` runs on your machine. Pin the marketplace with `#<tag>` to review first, or leave auto-update off.
