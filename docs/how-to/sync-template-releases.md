# Sync a copy of the template to a release

For a repository that copied the files the plugins cannot carry (`.github/workflows/`, `tools/`, `setup.sh`, `.claude/project.env`, `docs/conventions/`) and wants the template's later changes to them, without re-copying. `claude-hooks template-sync` merges each file three ways: your local edits survive where they do not overlap, and overlaps stay as conflict markers. Plugin skills, agents and hooks arrive through the plugins, not through this page ([Adopt the plugins](adopt-the-plugins.md)).

Its behaviour, file by file, is in [`template-sync`](../../plugins/guards/docs/commands/template-sync.md). This page is the order of steps.

## Releases

The template tags a whole release as `template-vX.Y.Z`, apart from the `vX.Y.Z` tags of the `claude-hooks` binary. A maintainer cuts one by running the `Template release` workflow on the trunk (see "Releases" in [the workflow](../workflow.md)). The tag carries no GitHub release or notes: read `git diff template-v1.2.0 template-v1.3.0` for what changed. GitHub's compare page starts from the common ancestor of the two, so it also shows this repository's own docs.

A tag holds the blank `AGENTS.md`, `docs/conventions/core.md`, `docs/conventions/testing.md`, `docs/explanation/security-model.md`, `docs/reference/architecture.md` and `docs/glossary.md`, from `skeleton/`. `main` holds this repository's own text in them: copy the template from a tag. If you copied `main`, copy each file of `skeleton/` over its namesake before you fill them in.

## 1. Write the lock once

Create `.claude/template.lock` with one line, naming the tag you copied the template from, and commit it. A full commit id of `main` works too, for a copy made before the first tag:

```
TEMPLATE_TAG=template-v1.2.0
```

Each run rewrites the file with `TEMPLATE_TAG`, `TEMPLATE_COMMIT` and the binary pin.

## 2. Say where the template is

`TEMPLATE_REPO` and `TEMPLATE_HOME` in `.claude/project.env` name the template's URL or path (empty: this repository on GitHub) and the files that keep their path in your repository. Every other template file lands under `vendor/claude-code-config/`. Their defaults are in `project.env`.

## 3. Sync on a branch

From your own terminal, with no Claude Code session open on the checkout (a session's hooks run commands from the merged `project.env`), on a clean branch that is not the trunk:

```bash
git switch -c chore/template-sync
.claude/bin/claude-hooks template-sync template-v1.3.0
```

It commits nothing. Read `git status`, which lists the files it added, and `git diff`.

## 4. Resolve and read

- Resolve each conflict marker.
- Apply by hand the diffs it prints for `.claude/settings.json` and `.gitattributes`: it never writes them.
- Read the diff of `setup.sh` and `.claude/project.env` before you run either: a merge makes them code that you or your hooks run.

## 5. Install the pinned binary and commit

The lock now holds the `claude-hooks` release the template commit contains, with its hashes. Run `bash setup.sh` so the binary in `.claude/bin/` is that release and has those hashes; it refuses another. Then commit and open the PR.

When `template-sync` warns that it wrote no pin, `setup.sh` fetches the latest release as before.

## A private copy that keeps the template's history

If your repository is a mirror or fork that shares commits with the template, merge its `main` instead: [Merge upstream main into a private copy](upstream-sync.md). Pick one of the two for a repository. They answer to different histories, and a repository does not move between them.
