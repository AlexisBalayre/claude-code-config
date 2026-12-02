# `trunk-update`

Event: run by the lead

From the main checkout, on the trunk (`GIT_TRUNK`, default `main`), moves the checkout, the trunk's ref and the index to origin's tip by a fast-forward, after a merge.
The tip is the commit `ls-remote` lists, copied into the lead's store (see [`store`](store.md)).
Every file lands from the store's objects: a forged object, a planted commit graph, a replace ref or a rewritten index in the shared repository changes none of them.
The command then delivers the tip's objects to the repository by `git fetch` from the store, with fsck on, moves the trunk's ref from the commit it read to the tip, and has git rebuild the repository's index from the tip under its own lock.

It accepts the local trunk ref only when the store holds its commit whole and shows it as an ancestor of the tip, and when the tracked files on disk match that commit's tree.
It compares through an index of the store's own, with the old commit's attributes and the repository's filter and line-ending settings, so the repository's index, which a worker can write, cannot claim a file unchanged.
Untracked and ignored files it leaves alone.
It runs no hook and no `core.fsmonitor`.
A change staged and not committed is dropped with the old index.

It exits 0 when the trunk moved, or is already at the tip with a clean checkout.
It exits 2, with nothing moved, in a worker session; from inside `.worktrees/`; off the trunk; when the trunk's commit cannot be copied whole; when origin cannot be read; when the trunk is not an ancestor of origin's tip; on a modified or deleted tracked file; on a file the tip adds that the checkout already holds, an ignored one included; and when git cannot list or copy what it needs.
It exits 1 if a step fails after the files began to move: read `git status` before anything else.
The lead takes a refusal to the user and runs no `git merge`, `git pull` or `git reset` in its place.
