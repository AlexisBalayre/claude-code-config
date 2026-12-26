# Merge upstream main into a private copy

For a private repository that keeps the template's git history: a fork, or a mirror made with `git clone --bare` and `git push --mirror`. `scripts/upstream-sync.sh` fetches the template's `main`, merges it into a new branch of your copy with a merge commit, and opens a draft PR. A repository made with "Use this template", or by copying files, shares no commits with the template: the script refuses it, and [Sync a copy of the template to a release](sync-template-releases.md) is the page for it. Use one of the two for a repository, not both.

The merge brings every file of the template, plugin sources included, at the template's `main` and not at a release. To stay on tagged releases, use `template-sync`.

## 1. Add the upstream remote

```bash
git remote add upstream https://github.com/AlexisBalayre/claude-code-config.git
```

The script's argument names another remote or a URL instead.

## 2. Run it

From your own terminal, not a Claude Code session, on a clean checkout:

```bash
scripts/upstream-sync.sh
```

It stops, and changes nothing, on a dirty tree, a shallow clone (run `git fetch --unshallow`), a branch of an earlier run that still exists, or when your copy already holds upstream's `main`. Otherwise it:

1. fetches your trunk and upstream's `main`, and branches `chore/upstream-sync-<sha>` from your trunk (`GIT_TRUNK`, default `main`);
2. merges upstream's `main` with `--no-ff`, keeping your own `AGENTS.md`, `docs/conventions/core.md`, `docs/conventions/testing.md`, `docs/explanation/security-model.md`, `docs/reference/architecture.md` and `docs/glossary.md`, and adding none you do not have. Upstream's text in them describes upstream; compare yours with `skeleton/` for new blank sections. A copy made from a `main` that already held upstream's text keeps that text as its own: before you fill them in, copy each file of `skeleton/` over its namesake, once;
3. runs `.claude/bin/claude-hooks verify` when that binary is there, since the `pre-push` hook refuses a tree without a green record;
4. pushes the branch and opens a draft PR with `gh`.

On a conflict it stops with the merge open. Resolve the files, run `git commit`, then run the last two steps yourself: `.claude/bin/claude-hooks verify`, `git push -u origin <branch>`, and `gh pr create --draft`.

A red verify or a failed push stops it with the merge committed on the branch. Fix the cause and run the same last steps. A rerun does not start over: it refuses while that branch exists, and names these steps. Delete the branch to begin again.

A copy whose script predates this step would merge upstream's text into those files. Run upstream's script instead, once:

```bash
git fetch upstream main && bash <(git show FETCH_HEAD:scripts/upstream-sync.sh)
```

## 3. Merge with a merge commit

Merge the PR with "Create a merge commit". A squash drops upstream's commits, so the next run conflicts on every file again. A repository that requires linear history cannot take these PRs: use `template-sync` there.

## 4. Run setup

After a merge that changes `tools/hooks-rs`, run `bash setup.sh` for the binary that matches the new source, as after any pull.
