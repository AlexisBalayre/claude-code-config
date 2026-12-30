# Hook catalog

Hooks are deterministic subcommands of one binary, `.claude/bin/claude-hooks <hook-name>`, wired
by the `guards` plugin in [`hooks.json`](../hooks/hooks.json) and run on lifecycle events: zero LLM cost, zero context, no
hallucination. You never invoke them; they fire automatically. Exit code `2` blocks the operation,
`0` allows it. `setup.sh` fetches the binary built from the checkout's sources and `claude-hooks worktree-create` copies it into
each new worktree. Every `PreToolUse` hook is registered with `onFailure: block`, so a missing or
crashed binary blocks the tool call instead of letting it through; the `Stop`, `PostToolUse` and
`SessionStart` hooks fail open.

Stack-specific values (commands, generated paths, naming pattern, trunk) come from
[`.claude/project.env`](../../../.claude/project.env), filled by `/guards:setup-project`. An empty value turns the
check off, so every hook no-ops harmlessly until the project is set up.

Each hook has its own file under [`commands/`](commands/), holding its description.

- [`quality-checks`](commands/quality-checks.md): `Stop`
- [`convention-spot-check`](commands/convention-spot-check.md): `Stop`
- [`comment-pruner`](commands/comment-pruner.md): `Stop`
- [`git-safety`](commands/git-safety.md): `PreToolUse(Bash)`
- [`push-gate`](commands/push-gate.md): `PreToolUse(Bash)`
- [`frozen-paths`](commands/frozen-paths.md): `PreToolUse(Edit|Write|NotebookEdit)`
- [`tool-result-size`](commands/tool-result-size.md): `PostToolUse`
- [`protect-generated`](commands/protect-generated.md): `PreToolUse(Edit|Write)`
- [`validate-file-naming`](commands/validate-file-naming.md): `PreToolUse(Write)`
- [`post-compact-state`](commands/post-compact-state.md): `SessionStart(compact)`
- [`source-check`](commands/source-check.md): `SessionStart`
- [`pin-check`](commands/pin-check.md): `SessionStart`

**Configure / disable:** an empty value in `project.env` turns its check off, and
`"guards@claude-code-config": false` under `enabledPlugins` in `.claude/settings.json` turns every hook off,
except in a lead and its workers: `lead` and `worker-launch` still load the main checkout's copy of the
plugin. To add a hook, see [The `.claude/` directory](../../../docs/explanation/claude-directory.md) ("New hook").

**Source:** the binary is built from [`tools/hooks-rs`](../../../tools/hooks-rs). The git hooks
`setup.sh` installs run its `pre-commit` and `pre-push` from the main checkout's copy, from a
worktree too: a binary rebuilt in a worktree changes nothing there, and main's is updated by running
`setup.sh` in main. Only when the common git directory is not the main checkout's `.git` (a separate
git dir, a bare repository, one cloned into `<dir>/.git` included, a `core.worktree` elsewhere, a submodule) do they run the copy
of the checkout they fire in. Git itself finds its directory through the worktree's `.git` file, so
whoever can rewrite that file can make git run hooks and config of their choosing; `worker-launch` denies a worker writes to it. The binary also
serves `added-lines`,
`check-dashes`, `check-agent-config`, `check-plugins`, `worktree-create`, `worktree-remove`,
`gate-lock`, `verify`, `store`, `audit`, `trunk-update`, `plugin-export`, `memory-lint`, `next-version` and the status line (`statusline`). Its
cases are `cargo test --release` there, and the `Hooks` workflow runs them with clippy on each PR that
touches the crate or a file its tests read: `setup.sh`, `plugins/guards/` (its `docs/` excepted),
`.claude/settings.json` or `.github/workflows/hooks-rs.yml`.
`.claude/bin/claude-hooks verify` runs the same fmt, clippy and test gates under the lock when the
branch touches one of these.
Outside a worker session, `verify`, `gate-lock`, `check-agent-config` and `worktree-remove` find the
main checkout by its path and name its repository to their git calls, since a worker can write its
worktree's git files. They refuse when `.git/commondir` exists, when `extensions.worktreeConfig` is
on, from a worktree nested in a worktree, from inside a `.git` directory, or from a directory a
link takes out of `.worktrees/`; when a worktree's git files point elsewhere, they refuse there
and `worktree-remove` keeps it.
By-hand git there is unsafe: see
[docs/workflow.md](../../../docs/workflow.md#commands-in-a-workers-worktree).

The subcommands below serve worker sessions: `worker-launch` wires `worker-permission`,
`worker-fence`, `message-form` and `worker-secrets` into the session it starts, the user runs `lead` and `workers`, any session runs
`verify` and `gate-lock`, and the lead runs the rest.

Each subcommand has its own file under [`commands/`](commands/).

- [`worker-permission`](commands/worker-permission.md): `PermissionRequest`
- [`worker-fence`](commands/worker-fence.md): `PreToolUse`
- [`message-form`](commands/message-form.md): `PreToolUse(SendMessage)`
- [`worker-secrets`](commands/worker-secrets.md): `PreToolUse`
- [`grant`](commands/grant.md): run by the lead
- [`worker-launch`](commands/worker-launch.md): run by the lead
- [`app-token`](commands/app-token.md): run by `watch` and the launch
- [`post`](commands/post.md): run by the lead
- [`thread`](commands/thread.md): run by the lead and `watch`
- [`launch-tick`](commands/launch-tick.md): run by the lead
- [`worker-merge`](commands/worker-merge.md): run by the lead
- [`install-drafts`](commands/install-drafts.md): run by the lead
- [`remove-path`](commands/remove-path.md): run by the lead
- [`store`](commands/store.md): run by the lead
- [`audit`](commands/audit.md): run by the lead
- [`trunk-update`](commands/trunk-update.md): run by the lead
- [`verify`](commands/verify.md): run before a push
- [`sandbox-run`](commands/sandbox-run.md): run by `verify`
- [`verify-queue`](commands/verify-queue.md): run by the lead
- [`gate-lock`](commands/gate-lock.md): run around a heavy command
- [`worker-tmux`](commands/worker-tmux.md): run by the lead
- [`lead`](commands/lead.md): run by the user
- [`workers`](commands/workers.md): run by the user
- [`ready-check`](commands/ready-check.md): tells whether a PR is ready for the user's merge
- [`board`](commands/board.md): the lead's screen of every open PR and worktree
- [`merge-poll`](commands/merge-poll.md): reports merged PRs to the lead's inbox
