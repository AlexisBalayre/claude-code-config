# `store <branch>`

Event: run by the lead

From the main checkout, copies origin's trunk (`GIT_TRUNK`, default `main`) and the commit of the local branch into the lead's store, below, and prints `store: <path>`, `base: <id>` (where the branch left the trunk, or the empty tree when they share no commit) and `head: <id>`, for the lead's own `git --git-dir <path>` reads. It exits 2 in a worker session, from inside `.worktrees/`, on a branch that does not exist, when origin cannot be read or has no trunk, and on a commit it cannot copy whole.

The lead's reads of commits (`board`'s verdicts and counts, the checks of `grant allow`, the merge of
`worker-merge`, the ancestor tests of `worktree-remove`, `store` and `verify <commit id>`) come from `store.git` in the state directory, a bare
repository of the lead's own that no worker can write. Objects enter it only by `git fetch`, which
names each by its content and checks it: from origin, or from the main checkout's repository for a
commit not pushed, by its id. An object rewritten under another id, a replace ref, a graft, a
shallow file, a commit-graph, a multi-pack-index, an `info/attributes` line or an alternate planted
in the repository therefore changes no read. A commit that cannot be fetched whole is not read:
`board` shows its merge as `failed`, `grant allow` and `worker-merge` refuse and `worktree-remove`
keeps the branch.
`board`, `grant allow` and `worktree-remove` stop, naming the file, when a `commondir` file points git at another repository.
A `verify` with no id, a worker's uncommitted files and the lead's fast-forward of the main checkout
after a merge are not read this way: [#135](https://github.com/AlexisBalayre/claude-code-config/issues/135) tracks that fast-forward.

The first run copies the trunk's whole history into the store, from origin, even in a partial or
shallow clone, and origin history that fails git's object checks (`fetch.fsckObjects`) is refused.
A read of origin takes the user and system config and, from the repository's, the `url`, `proxy`
and `uploadpack` of the remote `origin` and the `core.sshCommand`, `core.gitProxy`,
`core.askPass`, `ssh.*`, `http.*`, `credential.*`, `protocol.*` and `url.*.insteadOf` keys.
`board`, `grant allow` and `merge-poll` stop before they read origin when `extensions.worktreeConfig` is on or
unreadable, as `worktree-remove` does at its start.
