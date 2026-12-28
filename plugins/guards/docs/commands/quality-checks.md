# `quality-checks`

Fires on: `Stop`

When source files (`SOURCE_EXTENSIONS`) are dirty: `FORMAT_FIX_CMD` then `LINT_CMD` on the dirty files of the session's tree (its cwd when that is the main checkout or a worktree git registered for this repository, else the project checkout).
A tree a session built itself, its `.git` and `commondir` pointed back at this repository, is neither: its `project.env` is never loaded, and the project checkout's stands in.
The tree only picks the files: the commands (`FORMAT_FIX_CMD`, `LINT_CMD`, `INSTALL_CMD`) come from the main checkout's `project.env`, as in `verify` and `pre-commit`, and a command key left out stays empty: the environment is not consulted.
Blocks (exit 2) on a lint failure, showing the last 40 lines.
A main checkout's `project.env` it cannot read skips both commands, exits 1 and says why.
Typecheck and tests are deliberately not run here: `.claude/bin/claude-hooks verify` runs them before a push.
In a worker session (`AGENT_WORKER` set) it runs nothing, no command and no git: the hook runs outside the worker's sandbox, so the worker formats and lints itself.
With `DEPS_LOCKFILES` and `DEPS_DIRS` set, it first runs `claude-hooks ensure-deps`, which only clones here: where an install is due, or another `ensure-deps` is running in the tree or in the main checkout it would clone from, it skips both commands, exits 1 and says why ([Dependencies at the gates](../../../../docs/workflow.md#dependencies-at-the-gates)).
