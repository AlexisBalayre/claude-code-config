# `template-sync <tag>`

Event: run by hand, on a branch

Brings this repository's copy of the template from the release `.claude/template.lock` names to `<tag>`, a tag or a full commit id of `TEMPLATE_REPO`. It commits nothing: read `git diff`, resolve what it lists, commit.

Write the lock once and commit it: `TEMPLATE_TAG=<the tag or commit this repository was copied from>`. Each run rewrites it with `TEMPLATE_TAG` and `TEMPLATE_COMMIT`, conflicts or not, and refuses a later run when that tag no longer names that commit.

`TEMPLATE_REPO` and `TEMPLATE_HOME` of the main checkout's `.claude/project.env` say where the template is and which of its files keep their path; every other file lands under `vendor/claude-code-config/`.

For each file:

- changed in the template: merged with the local one by `git merge-file`; overlapping edits stay as conflict markers;
- added: written; a different local file is merged against an empty base;
- removed: deleted when the local file was never edited, else kept;
- deleted locally: not recreated in `TEMPLATE_HOME`; under `vendor/` it is written again, so that copy stays whole;
- a binary file, or a link, changed on both sides: kept;
- a path behind a local link: left alone.

A rename in the template is a removal and an addition: local edits stay on the old path.

`.claude/settings.json` is never written: its diff between the two releases is printed for you to apply.

A merged `setup.sh` or `.claude/project.env` is code your hooks run: read the diff before you run either.

Exit 0 when nothing is left to resolve, 1 when a file holds a conflict or was kept for you to resolve, 2 when it synced nothing (no lock, a dirty tree, the trunk, a moved tag). A failure midway also exits 2: `git restore .` and delete the files it added.
