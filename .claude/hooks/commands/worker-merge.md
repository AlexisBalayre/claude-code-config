# `worker-merge <handle>-<N> [--resolved <dir>]`

Event: run by the lead

Merges origin's trunk (`GIT_TRUNK`, default `main`), at the commit `ls-remote` lists, into the head of the branch checked out in the issue's worktree under `.worktrees/`, for a merge the worker's sandbox stops.
It makes the merge in the lead's store (see [`store`](store.md)), with rename detection off, so a branch edit to a file the trunk renamed is a modify/delete conflict, and writes nothing in the worktree or in the main checkout's repository.
The trunk tip's `.gitattributes` apply (`-merge`, `merge=`), so a merge driver of the user's own git config runs where they name it; a git without the `attr.tree` setting ignores them and merges those files by lines.
The merge commit carries the trailer `Agent-Session: <handle>-<N>`, takes `user.*` and `gpg.*` from the repository's config and is signed when `commit.gpgsign` is true; a branch with no commit of its own gets the trunk's commit.
It needs git 2.38 or later.
Its whole report goes to `logs/worker-merge-<handle>-<N>.log` in the state directory, replacing the last one, and it prints the report's first line (the commit's id, or that the branch holds the trunk) and `log: <path>`; on a conflict it prints the whole list of paths, as the lead acts on it, and the log's path.
The log opens without following a link, is refused with another hard link, and `logs` is refused when it is a link: a log it cannot write is a warning on stderr, with the whole report printed instead.
The report holds the commit's id, the paths the commit changes under `.claude/` (in any case) and, last, one command for the worker to run in its worktree, which is the log's last line: it fetches the commit from the store, with no `FETCH_HEAD`, moves the branch to it and checks out the files the commit changes, except under `.claude/`, where it updates the index alone and the lead writes the files.
It keeps that command in `merge-command.<handle>-<N>` in the state directory, replacing the last one, and the worker's `worker-permission` allows exactly that text.
Each `git` in it runs as `git -c core.fsmonitor= -c core.hooksPath=/dev/null`, so a `core.fsmonitor` or a `core.hooksPath` script that the worktree's config names runs nothing; the pin covers no other key (a hook the config defines, a filter or a URL rewrite, say), so run the command in the worker's sandbox, outside it only as `docs/workflow.md` says.
It stops before the branch moves on a symlink or a hard-linked file in the worktree's admin directory, in `.git/logs` or in `.git/refs` (not in `.git/objects`), on a branch that moved since, on a staged change, on an unstaged change to a file the commit changes, on an untracked file in the way of one it adds, ignored ones included, on a file or a link where it needs a directory, and on a directory it adds into that holds a `.git`.
Other changes and untracked files stay.
It enters no nested repository or submodule, whatever `submodule.recurse` says.
Its link check runs once and holds only while nothing else writes there, so before the user runs it every worker session is stopped, with no worker process left running, and relaunched after (`docs/workflow.md`).
A file outside `.claude/` that the worker's sandbox keeps it from writing stays as it was, modified and unstaged, for the lead to install.
A change or deletion of a file that sandbox hides from reads (`.env*`, `credentials*`) stops the command before the branch moves (`unable to stat` on macOS, `unsupported file type` or `cannot hash` on Linux): the user then runs it from their own terminal (`docs/workflow.md`).
On an added file of that kind the command does not stop first: it moves the branch, then `git restore` exits 255 on `unable to stat just-written file`, with the merge in place.
The command reuses any object the repository already holds, so the worker's own tree is only as sound as the object store it writes.
With `--resolved <dir>`, the files under `<dir>`, one per conflicting path and nothing else, replace the conflicts; `<dir>` is a directory of the state directory outside `handoffs/`, and a conflict that ends in a deletion, a link or a submodule cannot be given this way.
They apply only to the head and trunk tip whose conflicts a run without it reported, kept in `merge-conflict.<handle>-<N>` in the state directory.
It exits 0 on a printed command or on a branch that holds the trunk, and 1 on a conflict without `--resolved`, listing the paths, with no commit.
It exits 2 when run in a worker session or from inside `.worktrees/`; on a name that is not `<handle>-<N>`; on no worktree or several for the issue; when `HEAD` is not on a `<WORKTREE_BRANCH_PREFIX>/issue-<N>` branch of that issue; when the branch's commit cannot be copied into the store; when origin cannot be read; on a `<dir>` it refuses, one that holds a link, misses a conflicting path or holds another file, or one given where nothing conflicts; on a copy for a conflict whose merged entry is a link or a submodule; on `--resolved` before a run without it reported those conflicts; on a changed path that holds a control character or is not UTF-8; and when the merge or its commit fails.
