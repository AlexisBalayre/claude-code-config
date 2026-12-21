# `install-drafts <handle>-<N> <copy-dir>`

Event: run by the lead

Writes every file of `<copy-dir>`, the staged copy of a worker's protected drafts that the lead read, to the same path in the issue's worktree under `.worktrees/`, creating the directories it lacks.
A new file takes the copy's mode.
An existing file keeps its mode and gains the copy's execute bits, as a draft a file tool wrote has lost them; it never loses one, so a bit to clear goes to the user.
It reads each file back, and prints one line per file installed.

It exits 2, with nothing installed, when run in a worker session or from inside `.worktrees/`; on a name that is not `<handle>-<N>`; on no worktree or several for the issue; on a `<copy-dir>` that is itself a symbolic link, or that resolves, links followed, to the issue's worktree or `handoffs/` in the state directory, or below either, which the worker can rewrite; on a `<copy-dir>` that does not resolve to somewhere below the state directory, the rest of which the worker's sandbox denies it (a `WORKER_ALLOWED_WRITES` path inside the state directory still passes); on a copy holding a link, a file with a second hard link or a special file; on a copy with no file, or with a path that still spells `.claude` as `dot-claude`; on a draft it cannot read, or an existing target it cannot open for writing; on a symbolic link anywhere on a target's path from the worktree root down, or a target with a second hard link; and on a file where a target needs a directory, or the reverse.
A write that fails after those checks (a new file in a directory that cannot be written), or a refusal in the write pass because a running worker planted a link after the checks, exits 2 with the earlier files installed; run it again.

A worker still running cannot make a write go through a link: each target opens one component at a time from the worktree root, without following a link (`O_NOFOLLOW`), so a link planted between the checks and the write is refused by the write's own open and nothing is written through it. The worker need not stop. A file is replaced whole: the draft is written to a new name beside the target (`.<name>.install-<pid>`), read back, and swapped in with `renameat`, so a running worker never reads a target empty or half written, and a link at the target's name is replaced, never followed.
