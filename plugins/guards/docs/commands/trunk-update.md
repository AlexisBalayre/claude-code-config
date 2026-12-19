# `trunk-update`

Event: run by the lead

From the main checkout, on the trunk (`GIT_TRUNK`, default `main`), moves the checkout, the trunk's ref and the index to origin's tip by a fast-forward, after a merge.
The tip is the commit `ls-remote` lists, copied into the lead's store (see [`store`](store.md)), and it is copied before the local trunk's commit is read, so a shallow or blobless clone is never asked for history it lacks.
Every file lands from the store's objects: a forged object, a planted commit graph, a replace ref or a rewritten index in the shared repository changes none of them.
The command then delivers the tip's objects to the repository by `git fetch` from the store, with fsck on, moves the trunk's ref from the commit it read to the tip, and has git rebuild the repository's index from the tip under its own lock.

It accepts the local trunk ref only when the store holds its commit whole and shows it as an ancestor of the tip, and when the tracked files on disk match that commit's tree.
It compares through an index of the store's own, with the old commit's attributes and the repository's filter and line-ending settings, so the repository's index, which a worker can write, cannot claim a file unchanged.
It writes the files under the tip's attributes, as a plain fast-forward does.
Untracked and ignored files it leaves alone.
It runs no hook and no `core.fsmonitor`.
A change staged and not committed is dropped with the old index.

It refuses when an attribute, in the tip's `.gitattributes` or the old commit's, names a filter driver for a file the tip adds, changes or turns into another type (a link into a file, say) and that driver has a `smudge` or `process` command in the git config (git-lfs, git-crypt): the store holds neither such a filter's data nor a remote to fetch it from, so the move would fail partway.
A smudge or process filter that no attribute names for those files, such as the one `git lfs install` writes to the global config, does not stop it, and neither does a checkout already at the tip.
Move the checkout by hand when it refuses.

The compare runs a clean filter in the store too.
git-lfs's works there; one that needs a key or data the store lacks (git-crypt's) fails or hashes other bytes, so the compare refuses even when the tip touches no such file.
The refusal then says that a clean filter applies and to compare and move by hand.

It exits 0 when the trunk moved, or is already at the tip with a clean checkout.
It exits 2, with nothing moved, in a worker session; from inside `.worktrees/`; off the trunk; when the trunk's commit cannot be copied whole; when origin cannot be read; when the trunk is not an ancestor of origin's tip; on a modified or deleted tracked file, or a compare that a clean filter makes fail; on a file the tip adds that the checkout already holds, an ignored one included; on a folder the tip replaces by a file that holds anything the tip does not delete; when a smudge or process filter applies to a file the tip changes; and when git cannot list or copy what it needs.
It exits 1 if a step fails after the files began to move: read `git status` before anything else.
The lead takes a refusal to the user and runs no `git merge`, `git pull` or `git reset` in its place.
