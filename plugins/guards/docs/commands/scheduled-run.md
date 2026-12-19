# `scheduled-run`

Fires on: none (run by hand or from a scheduler such as cron)

`claude-hooks scheduled-run --state <dir> --prompt <file> --snapshot <program> --max-budget-usd <usd> [--check <program>] [--model <model>]` runs one headless `claude -p` job over the time since its last accepted run.
The command installs no schedule.

## The window

A run covers the time from the end of the last accepted run to now, in Unix seconds.
`<state>/window` holds that end, and the first run starts at 0.
Give each job its own state directory.
The lock in it refuses a second run while one is going.

The command runs unsandboxed, trusts these files and runs these programs.
Keep the state directory, the prompt file and both programs where no sandboxed session can write them: not in a worktree, `/tmp` or `$TMPDIR`.

## The inputs

The command runs `<program> <since> <until> <dir>` for the `--snapshot` program, which fills the empty directory `<dir>`, `<state>/inputs`, with the files the job reads.
Copy the files in: do not link them.
Leave the copied directories writable, so the command can remove them.
The snapshot program keeps the caller's working directory, so it can read the repository a job is started in.
Name a program by its path, since a bare name is looked up on `PATH`.

`claude` then runs in that directory with the prompt and the window on its standard input, and the directory is removed after it, or before the next run when this one was killed.
It gets `--strict-mcp-config --tools Read,Glob,Grep --no-session-persistence --restricted --permission-mode dontAsk` and the budget, so it has no tool that writes or runs code.
`--restricted` loads no user, project or local settings and keeps the file tools inside the directory.
A sign-in that comes from one of those files, through `apiKeyHelper` or an `env` block, therefore does not reach the run: set it in the scheduler's environment.
The scheduler's `PATH` must hold `claude`.

## The output

A run is accepted when the snapshot program and `claude` exit 0, `claude` reports a successful result that is not empty, and the `--check` program exits 0.
The check runs as `<program> <output> <since> <until>`.
What the two programs print goes to standard error, so standard output holds the output's path alone.

An accepted run writes `<state>/<since>-<until>.md`, moves the window, then prints that path.
A refused run leaves the window where it was and exits 1, so the next run covers the same time again.
It keeps `claude`'s result text, or all it printed when there is none, in `<state>/<until>.rejected`.
The command exits 2 when it cannot run or cannot write its files: a missing or unknown flag, an unreadable prompt or window file, a window that ends after now, or another run holding the lock.
It deletes no output, so remove old `.md` and `.rejected` files when you no longer need them, and keep `window`.
