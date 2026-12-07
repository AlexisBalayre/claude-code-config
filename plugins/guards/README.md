# guards

The session hooks of the claude-code-config template, for other repositories. This repository keeps its own in `.claude/settings.json` and does not enable the plugin: it builds the binary from its own source, and both would run each hook twice.

Install with `--scope project` only: `claude plugin install guards@claude-code-config --marketplace AlexisBalayre/claude-code-config --scope project`. The hooks run `.claude/bin/claude-hooks` in the project, and the release the plugin runs is the tag in `PIN`. Until the binary is there, the hooks that block (git, push, frozen and generated paths, file names) refuse every call, so install the binary first. Start Claude Code at the git root, and from there run `sh <plugin dir>/scripts/claude-hooks-setup` (it refuses elsewhere): it downloads the pinned release's binary to `.claude/bin/claude-hooks`, records the tag beside it and writes the git `pre-commit` and `pre-push` hooks, leaving any hook that is not its own alone. When `core.hooksPath` points outside the repository's git directory, it installs the binary, writes no hook and exits non-zero, naming the two lines to add to your hooks by hand. Each generated git hook copies `.claude/bin/claude-hooks` into a fresh folder in the git directory, checks the copy against the sha256 the setup recorded (`shasum` or `sha256sum` must exist) and runs that copy, so a checkout that swaps the binary or links `.claude/bin` elsewhere makes the hook refuse; rerun the setup after a new download. The hook also hashes the lines of `.claude/project.env` that name `LINT_CMD`, `INSTALL_CMD`, `DEPS_LOCKFILES` or `DEPS_DIRS` (comments left out) and refuses once they differ from the setup's: read the diff, then rerun the setup. Other keys may change freely here, but `FORMAT_FIX_CMD`, `TYPECHECK_CMD` and `TEST_CMD` run from the checkout elsewhere, and the `Stop` hook's `quality-checks` runs `FORMAT_FIX_CMD`, `LINT_CMD` and `INSTALL_CMD` with no pin, so a session opened on a hostile branch runs them. The pin covers the lines, not what they run: a `LINT_CMD` of `npm run lint` still runs the branch's `package.json`, so read a branch before you commit on it. The binary reads the file again after the hook hashes it, so deny sandboxed sessions writes to `.claude/project.env` too. The hook hashes both the main checkout's `project.env` (what a current binary reads) and the one of the checkout it fires in (what the released binary still reads), the second only when it is another file, and refuses unless each file's lines hash to one of the pins the last setup took: the main checkout's lines and, when it ran in a worktree, that worktree's own. A file passes when its lines hash to any one of those pins, so a change refuses only when the new lines match none of them: read it and rerun the setup in the checkout that holds it (a rerun replaces the earlier worktree's pin), and rerun it after `/adapt-to-project` fills the lines. With a separate git directory, a bare repository (one cloned into `<dir>/.git` included) or a `core.worktree` elsewhere the hook hashes only the file of the checkout it fires in, and a setup run in a worktree pins only that worktree's lines. Deny sandboxed sessions writes to the git directory, whose folder holds the copy. There is no checksum of the download, as in `setup.sh`. Rerun it after the pin moves; `claude-hooks pin-check <plugin dir>/PIN` warns (exit 1, as `source-check` does) when the installed tag differs from the pin, once `PIN` moves to a release that ships it. A new hook subcommand works in a project only once a release ships it and `PIN` moves to that release.

| Hook | Event | Does |
| --- | --- | --- |
| `quality-checks`, `convention-spot-check` | Stop | Runs the project's checks and flags code that breaks its conventions |
| `comment-pruner` | Stop | Reports comments the session added |
| `git-safety`, `push-gate` | PreToolUse, Bash | Refuse destructive git and an unchecked push |
| `frozen-paths`, `protect-generated`, `validate-file-naming` | PreToolUse, edits | Refuse writes to frozen and generated paths and to badly named files |
| `tool-result-size` | PostToolUse | Warns about a large tool result |
| `source-check`, `post-compact-state` | SessionStart | Checks the binary against its source and restores state after a compact |

The agent is `guards:comment-pruner`. The pinned release's hook still prints the bare name `comment-pruner`, which does not resolve to a plugin agent; dispatch `guards:comment-pruner` yourself until a later pin prints it; the source here already prints it when run as a plugin hook.

The worker templates (`worker-prompt.md`, `worker-settings.json`, `workers.tmux.conf`) are built into the binary, so `worker-launch` works in a project with no `.claude/worker/`. A project that has its own copy of one of them keeps using it.

## What a plugin cannot carry

These stay with the adopter: the git hooks (the setup script installs them), `.github/workflows/`, permissions, the sandbox, `env`, `statusLine`, `.claude/project.env`, `docs/conventions/` and `.claude/rules/`.

## Trust

The hooks run `.claude/bin/claude-hooks` from the project, outside the sandbox. Whoever can write that file controls what runs:

- Keep the binary out of git, and deny writes to `.claude/bin` both in your sandbox settings and with an `Edit(/.claude/bin/**)` rule in `permissions.deny` (the Edit and Write tools ignore the sandbox), so a session cannot replace it.
- Install at project scope. At user scope, every repository you open runs its own `.claude/bin/claude-hooks`, including one that commits it.
- With auto-update on, new hook code from `main` runs on your machine. Pin the marketplace with `#<tag>` to review first, or leave auto-update off.
