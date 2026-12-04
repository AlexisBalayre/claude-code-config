# `remove-path <handle>-<N> <path>...`

Event: run by the lead

Deletes each `<path>`, a path from the root of the issue's worktree under `.worktrees/`, `.claude/` paths included, without following a link.
It prints one line per path: `removed <path>`, or `gone <path>` when the file or a folder on the way is missing, so a rerun after a partial run is safe.

A path names a file or a symbolic link, which it removes as a link: the link's destination stays. A file with a second hard link is removed too, as unlinking drops only the name.

It exits 2 when run in a worker session or from inside `.worktrees/`; on a name that is not `<handle>-<N>`; on no worktree or several for the issue; on no path; and on a path that is empty, absolute, holds an empty, `.` or `..` part or a character other than letters, digits, `.`, `_`, `-` and `/`. Every path is checked for its shape before the first delete, so such a refusal removes nothing.
It also exits 2 on a symbolic link or a file where a folder is needed on a path, and on a last name that is a folder or a special file; the paths before it are already removed, so run it again without them.

A worker still running cannot make a delete go through a link: each path opens one component at a time from the worktree root, without following a link (`O_NOFOLLOW`), and the last name is removed with `unlinkat`. The worker need not stop.
