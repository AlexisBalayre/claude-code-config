# `template-sync <tag>`

Event: run by hand, on a branch

Brings this repository's copy of the template from the release `.claude/template.lock` names to `<tag>`, a tag or a full commit id of `TEMPLATE_REPO`. It commits nothing: read `git status`, which also lists the files it added, and `git diff`, resolve what it lists, commit. Run it with no Claude Code session open on the checkout, since a session's hooks run commands from the merged `.claude/project.env`.

Write the lock once and commit it: `TEMPLATE_TAG=<the tag or commit this repository was copied from>`. Each run rewrites it with `TEMPLATE_TAG`, `TEMPLATE_COMMIT` and the binary pin below, conflicts or not, and refuses a later run when that tag no longer names that commit.

The pin is `HOOKS_TAG`, the newest `vX.Y.Z` tag of `TEMPLATE_REPO` that the template commit contains, and one `HOOKS_SHA256_<os>-<arch>` per binary that release's `SHA256SUMS` lists, fetched by `curl` from the main checkout's `HOOKS_RELEASE_URL`. `setup.sh` then fetches that release and refuses a binary with another hash, so run it after a sync. It writes no pin, with a warning, when `HOOKS_RELEASE_URL` does not end in `/latest/download`, the commit contains no such tag, or the release has no `SHA256SUMS` or one that lists no binary.

`TEMPLATE_REPO` and `TEMPLATE_HOME` of the main checkout's `.claude/project.env` say where the template is and which of its files keep their path; every other file lands under `vendor/claude-code-config/`. A relative `TEMPLATE_REPO` starts at the main checkout.

The template is read in the store of the state folder (`~/.agent-work/<checkout>/store.git`), not in this repository, whose objects a worker can write.

For each file:

- changed in the template: merged with the local one by `git merge-file`; overlapping edits stay as conflict markers;
- added: written; a different local file is merged against an empty base;
- removed: deleted when the local file was never edited, else kept;
- deleted locally: not recreated in `TEMPLATE_HOME`; under `vendor/` it is written again, so that copy stays whole;
- in `TEMPLATE_HOME` but only under `vendor/`, where an older `TEMPLATE_HOME` had put it: moved to its path, then treated as above;
- a binary file, or a link, changed on both sides: kept;
- a path behind a local link: left alone;
- a file git ignores: never written or deleted, since `git status` and `git diff` would not show it.

Removals come first, then each `.gitignore`, so a release's new ignore lines apply to its own files. A rename in the template is a removal and an addition: local edits stay on the old path.

It stops before writing anything when `core.fileMode` or `core.symlinks` is false, or git converts one of the template's files on checkout (`core.autocrlf`, an eol attribute, `ident`, a filter), since an unedited file would read as edited. It stops too when one of them is flagged skip-worktree or assume-unchanged, which hides its edits from `git status` and `git diff`.

It stops midway, leaving that file unwritten, when an attribute or a filter would make `git diff` show other bytes than those to be written.

A template path that a disk could write elsewhere (a part that is not plain printable ASCII, a `.git` part, two paths that differ only in case) stops the run.

`.claude/settings.json` and every `.gitattributes`, which says what `git diff` shows, are never written or removed, and no `.gitattributes` is copied under `vendor/`: their diffs between the two releases are printed for you to apply.

A merged `setup.sh` or `.claude/project.env` is code that you or your hooks run: read the diff before you run either.

Exit 0 when nothing is left to resolve. Exit 1 on a conflict, or on a file it cannot merge or write (a binary file or a link changed on both sides, a path behind a local link, a file git ignores); a `kept` line about a removal or a deletion exits 0. Exit 2 when it stops: no lock, a dirty tree, the trunk, a moved tag, a release whose tags or `SHA256SUMS` it cannot fetch, a converting checkout, a flagged file, or a failure midway, after which `git restore .` and delete the files it added. It also exits 1, having synced nothing, when the repository cannot be pinned (`extensions.worktreeConfig`).
