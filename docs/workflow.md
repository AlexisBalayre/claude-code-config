# How I work: the worktree-first loop

This config is built around one habit: **never work on the trunk (`main` by default), one git
worktree per unit of work.** Everything else (the safety hook, the statusline, the compaction hook, the way agents
are dispatched) exists to support that habit. This page explains the loop and how the config
enforces it.

## Why worktrees

A [git worktree](https://git-scm.com/docs/git-worktree) is a second checkout of the same repo
on its own branch, in its own directory. Instead of stashing and switching branches in one
working copy, each task gets an isolated directory under `.worktrees/`.

This matters more with an agent in the loop:

- **No accidental commits to `main`.** Plain `git commit` from a worktree lands on that
  worktree's branch, not `main`.
- **Parallel work is real, not simulated.** A long review can run in one worktree while you
  start the next feature in another. Subagents can be dispatched with `isolation: worktree`
  to work on an isolated copy without touching yours.
- **Clean blast radius.** A throwaway experiment lives in its own directory and is deleted
  wholesale, not unwound commit by commit.

## The loop

```
.claude/bin/claude-hooks worktree-create my-feature   # .worktrees/my-feature on branch feature/my-feature
  └─ cd .worktrees/my-feature
       ├─ explore + plan (read 2-3 neighbours; match patterns)
       ├─ TDD: red → green → refactor       (red first)
       ├─ Stop hook gates every response     (format/lint dirty files)
       ├─ core:convention-checker before commit (≥3 source files changed; not in a worker)
       ├─ commit (pre-commit lints staged files; lands on feature/ branch, never main)
       ├─ .claude/bin/claude-hooks verify    (lint, typecheck, tests; stamps the tree green)
       └─ open PR  →  /pr-description  →  CI review (pr-ci-review)  →  /address-review-comments
.claude/bin/claude-hooks worktree-remove my-feature   # the worktree, then its branch once no work is lost
.claude/bin/claude-hooks worktree-remove --merged     # the same for every worktree whose tip a merged PR shipped
```

## What enforces it

| Mechanism | File | What it guarantees |
| :-------- | :--- | :----------------- |
| Branch protection | `claude-hooks git-safety` | Blocks `git checkout -b` on the trunk, blocks pushes to the trunk, blocks `git reset --hard` and `rm -rf`. |
| Worktree creation | `claude-hooks worktree-create` | `.claude/bin/claude-hooks worktree-create <name>` always makes `.worktrees/<name>` on `feature/<name>` and runs `INSTALL_CMD`, unless [the gates install](#dependencies-at-the-gates). |
| Worktree removal | `claude-hooks worktree-remove` | `.claude/bin/claude-hooks worktree-remove <name>...` keeps a worktree with uncommitted or untracked files (ignored ones go with it), a detached HEAD, or a branch outside `<prefix>/` (`WORKTREE_BRANCH_PREFIX`). It deletes the branch once a PR merged into `GIT_TRUNK` shipped its tip, along with `origin`'s copy while that is still at the tip, or once `origin`'s copy holds every commit. `--merged` does the same for every worktree whose tip a merged PR shipped, and keeps the rest. |
| Quality gate | `claude-hooks quality-checks` | On every `Stop`, runs `FORMAT_FIX_CMD` and `LINT_CMD` (from `.claude/project.env`) on the dirty files of the session's checkout or worktree; blocks on a lint failure. An empty key skips that check. In a worker session it runs nothing: the worker runs both inside its sandbox, and `verify` lints. |
| Push gate | `claude-hooks verify`, `claude-hooks pre-push` | `.claude/bin/claude-hooks verify` runs `LINT_CMD`, `TYPECHECK_CMD` and `TEST_CMD`, plus the hooks crate's fmt, clippy and tests when the branch touches `tools/hooks-rs` or a file its tests read ([hooks README](../plugins/guards/docs/README.md)), and `tools/review`'s install, typecheck and tests when it touches that package or a file its tests read ([the review tooling's gates](../plugins/guards/docs/commands/verify.md#the-review-toolings-gates)), on the committed tree and records it as green; `pre-push` refuses a tree without that record, and a PR above the size cap. A worker's sandbox has no cargo or npm registry, and neither gate adds one, so the lead runs verify for a worker branch that touches one of these. `setup.sh` installs the git hooks, which run the main checkout's binary, from a worktree too (the firing checkout's own when the git directory is not the main checkout's `.git`, as with a bare repository, one cloned into `<dir>/.git` included, or a `core.worktree` elsewhere), and refuse the commit or push when it is missing, and fetches the hooks binary built from the checkout's `tools/hooks-rs` (or builds it with cargo when no release matches; re-run it after a pull that changes the crate or `.claude/template.lock`, whose `HOOKS_TAG` it fetches in place of the latest release), which `worktree-create` copies into each new worktree. |
| First push and merge | `claude-hooks push-gate` | Asks the user before a push that can create a branch on `origin` and before a `gh` call that can merge. |
| Context survival | `claude-hooks post-compact-state` | Re-injects the session's directory, the project checkout's branch, worktrees and open PRs after compaction. |
| Visibility | `claude-hooks statusline` | Shows the active worktree branch, context usage, and cost in the statusline. |
| `CLAUDE.md` | repo root | States the rule in always-on context: PRs only, worktrees only, never the trunk. |

## Dependencies at the gates

With `DEPS_LOCKFILES` and `DEPS_DIRS` both set in `.claude/project.env`, `worktree-create` installs nothing. `claude-hooks ensure-deps` runs instead before `verify`'s gates, before `pre-commit`'s lint and before the `Stop` hook's format and lint; run it yourself before any other command that needs the dependencies. It does nothing while the folders it last made are there and the keys, `INSTALL_CMD` and the lockfiles are unchanged. It records that in the tree's git directory, except for the main checkout, whose record is `deps-stamp` in the lead's state directory, where a worker's sandbox cannot write it.

Otherwise:

- **A worktree under `.worktrees/` that matches the main checkout** (same keys, `INSTALL_CMD` and lockfile contents) gets copy-on-write clones of the main checkout's folders: `clonefile` on APFS, a reflink on btrfs or XFS. It runs `INSTALL_CMD` instead when the filesystem cannot clone, a folder is missing from the main checkout or holds a virtualenv (`pyvenv.cfg`), or the main checkout's last `ensure-deps` was for other lockfiles or failed.
- **A worktree under `.worktrees/` that differs** is never installed by a gate, since an install runs the new packages' scripts. The gate fails and prints `ensure-deps --install <commit id>`, naming the worktree's `HEAD`; while `project.env` or a lockfile is uncommitted, it asks for a commit first instead. Close the worker session in that worktree, read the diff of the lockfiles, `project.env` and the package manifests, then run the command there. It removes each `DEPS_DIRS` folder of the worktree before `INSTALL_CMD` runs, and refuses one that is a link. It refuses unless `HEAD` is that commit, `project.env` and each lockfile on disk equal it, and the tree holds no other change and no untracked file. It compares with the tree's `.gitattributes` and `core.autocrlf` off, since either can make a changed file compare equal: a file they convert at checkout (`eol=crlf`, `ident`, `working-tree-encoding`, Git LFS) differs, so such a tree cannot go through `--install`, and nor can any tree under a git too old for `--attr-source`. It reads the commit from [the lead's store](#commands-in-a-workers-worktree), not from the objects a worker writes. It refuses, naming each, every file a committed `.gitignore` ignores outside `DEPS_DIRS` (an `.npmrc`, a tool cache such as `.ruff_cache`, a `target/` folder), since the install may read it, except `.claude/bin`; `.git/info/exclude` is not read, your global excludes are. It also refuses a folder git cannot open. It also refuses each submodule path outside `DEPS_DIRS` that is neither missing nor an empty folder, since no listing looks inside one: `git worktree add` leaves them empty, and an install that needs a submodule's files cannot go through `--install`. In your own worktree: commit the lockfile and manifest alone (with no other source file staged, `pre-commit` passes), `git stash push -u -m <tag>`, install, then `git stash apply <sha>`, the `<sha>` from `git stash list --format='%H %gs'`: every worktree shares the stash stack, so a bare `pop` can take another's entry.
- **The main checkout, or a worktree kept elsewhere,** runs `INSTALL_CMD`.
- **The `Stop` hook** only clones. Where an install is due, or another `ensure-deps` is running in the tree or in the main checkout it would clone, it skips format and lint, without blocking, and says why. A gate waits for that other run, and names the lock it waits for.

Each folder must be ignored by git, hold no tracked file and be reached through no link, and no two may repeat or hold one another. A worker's sandbox reaches no package registry, so an install there fails unless `WORKER_ALLOWED_DOMAINS` and `WORKER_ALLOWED_WRITES` allow it. In a worker (`AGENT_WORKER` set), or while a merge or a cherry-pick is under way (neither remedy above can run then), `pre-commit` only warns when the dependencies are not ready, and still runs lint; `verify` refuses. When every staged source file is a lockfile, `project.env` or a package manifest, `pre-commit` anywhere warns and skips lint instead: that commit may be the one `--install` waits for.

Limits:

- The lead's `verify <head>` uses neither a worker's dependency folders nor its record: it runs `INSTALL_CMD`, [in its sandbox](../plugins/guards/docs/commands/verify.md#the-sandbox), in a fresh checkout of that commit, so read the lockfile diff first.
- A main checkout with no record in the state directory is trusted to match its lockfiles, unless it still has the old `.git/deps-stamp` (never read): then worktrees install instead of cloning until main's own gate runs. After a pull that changes the lockfiles, install there.
- A clone keeps absolute paths its files hold: pnpm's `node_modules/.bin` shims still name the main checkout.
- A clone is made in `.<folder>.deps-staging` beside its destination, and the folder it replaces waits in `.<folder>.deps-old`. A run killed midway can leave either, untracked and not ignored, until the next `ensure-deps` that clones removes it; delete it by hand otherwise.

## Commands in a worker's worktree

A session in a worktree may be able to write its `.git` file, its admin directory (`.git/worktrees/<id>/`, `commondir` included) and `.git/commondir`. Each can point git at a repository the worker wrote, whose config names a command that git then runs in your shell, outside the worker's sandbox. `worker-launch` denies its workers writes to the `.git` file, the admin directory's `commondir` and `gitdir`, and on macOS `.git/commondir`.

`claude-hooks verify`, `gate-lock`, `check-agent-config` and `worktree-remove` find the main checkout by its path and name the repository to their own git calls in the environment. They refuse when `.git/commondir` exists, when `extensions.worktreeConfig` is on, from a worktree nested in a worktree, from inside a `.git` directory, or from a directory a link takes out of `.worktrees/`. The last two read the shell's `PWD` too: a `PWD` inside `.git` is refused wherever it leads, and so is one that still names a worktree when the current directory is outside the checkout. A link entered with `cd -P`, or whose physical path your shell reports, goes unseen when it leads to a repository the worker wrote outside the checkout, so run these commands from the main checkout or the worktree's root. When a worktree's git files point elsewhere, they refuse there and `worktree-remove` keeps it. The environment holds the config git reads, against a rewrite during the run too, but not the refs: git follows a `commondir` written mid-run to read and write them, which gives a worker nothing it lacks, since it can write the refs. This covers their git calls only. `verify` runs the branch's code (lint config, tests, build scripts, harnesses) in [its sandbox](../plugins/guards/docs/commands/verify.md#the-sandbox). Still read a diff before you verify it: with no [host list](../plugins/guards/docs/commands/verify.md#the-host-list) the network is open to that code, it can leave a build folder that changes a later run's result, on macOS a process that leaves its session outlives the run, and a token in `.git/config` is readable. `worktree-create`, the pre-commit hook and the `Stop` hook run a branch's installs and code with no sandbox.

One race stays open. `git worktree remove` checks for uncommitted files by running `status` through the worktree's `.git` file and admin directory, so a worker that rewrites them during the removal can have it read a nested repository's config. Close the worker's session before you remove its worktree.

By hand, any git command run in the worktree is unsafe (`status`, `diff`, `log`, `show`, `add`, `commit`, `checkout`, `merge`), and so is whatever runs git there for you: a git-aware shell prompt or an editor. In the main checkout, the worker can write the index too, so `status`, a `diff` against the index or the working tree, and a prompt that runs them can reach a nested repository it planted. Read the branch from the lead's own store instead, after checking that `.git/commondir` does not exist and `extensions.worktreeConfig` is off:

```sh
test ! -e .git/commondir &&
  test "$(git config --file .git/config --bool --default false extensions.worktreeConfig)" = false &&
  .claude/bin/claude-hooks store feature/issue-<N> &&
  git ls-remote origin refs/heads/main  # must print <base>
git --git-dir <store> diff <base>...<head>
```

`store` prints `<store>`, `<base>` and `<head>`. A `<base>` that is the empty tree (`4b825dc642cb6eb9a060e54bf8d69288fbee4904`) means the branch shares no commit with the trunk: stop there. When `<base>` is otherwise not the SHA `ls-remote` prints, the diff can hide a change the merge makes: have the worker take the trunk with `worker-merge` (below), and run these commands again once it has.

For a trunk merge the worker's sandbox stops, run `.claude/bin/claude-hooks worker-merge <handle>-<N>` from the main checkout: it makes the merge in the lead's store, writes nothing in the worktree, never pushes, and prints the command the worker takes the commit with. Under `.claude/` that command updates the index alone: once it has run, and you have read the commit's changes there, run `.claude/bin/claude-hooks worker-merge <handle>-<N> --install-left` from the main checkout: it writes each changed or added file into the worktree from the commit in the store, with its mode, deletes each deleted one, reports each as `installed` or `gone`, and refuses a link or a file the worker changed in the worktree. On a conflict it makes no commit: run it again with `--resolved <dir>`, your reviewed copy of each conflicting file, which it takes only for the head and trunk tip it just reported. When another command has to run in the worktree, name the repository yourself, from the main checkout. Find the admin directory by the `gitdir` files, never through the worktree's `.git` file, which the worker writes: its name can differ from the worktree's. Exactly one must match, and its `HEAD`, which the worker can write too, must still name the worker's branch:

```sh
wt="$PWD/.worktrees/issue-<N>"             # the worktree's directory, slug included
grep -lxF "$wt/.git" .git/worktrees/*/gitdir   # exactly one line
admin="$PWD/.git/worktrees/<id>"           # the directory of that line
cat "$admin/HEAD"                          # ref: refs/heads/feature/issue-<N>
cat "$admin/commondir"                     # ../..
test ! -e .git/commondir &&
  test "$(git config --file .git/config --bool --default false extensions.worktreeConfig)" = false &&
  GIT_DIR="$admin" GIT_COMMON_DIR="$PWD/.git" GIT_WORK_TREE="$wt" \
  git -C "$wt" -c core.fsmonitor= -c core.hooksPath=/dev/null status --ignore-submodules=all
```

A path the worker's sandbox hides from reads (`.env*`, `credentials*`) is taken like one under `.claude/`: whether the commit adds, changes or deletes it, the command updates the index alone for it, and the report names it. Install it as a protected file, from the store as above (or delete it); for a path outside `.claude/`, stop the worker first (`worker-tmux stop`, no process of it left, a background one included, since the worker can write that folder and plant a link the install would follow), then relaunch it (a link the worker planted before it was stopped is still followed by a by-hand delete: #259 tracks it); until then it shows as modified, untracked or deleted. The command still stops before the branch moves on uncommitted work and on an untracked file in the way, ignored ones included. It also stops, naming the path, when it cannot read a path the commit changes or deletes, or a folder above one it adds, and the name is not in `HIDDEN_NAMES`. The line proves no deny: a Read deny from a settings layer the launcher does not know (the user's own, say) can hide the path, and so can a file mode, a special file or an uncommitted delete the worker made. A path the sandbox hides from a stat looks like a missing one, so an added path there is not seen. When that stop fires, do not retry until the user has either added the name to `HIDDEN_NAMES` (so the next take leaves it to you) or found what hides it; then run `worker-merge` again.

Each `git` in the printed command is itself pinned with `-c core.fsmonitor= -c core.hooksPath=/dev/null`, so a planted monitor or hooks-path script runs nothing. That covers those two keys only: a hook defined in the config (`hook.<name>.command`, git 2.54 or later), a URL rewrite and a filter still run. Run the command in the worker's sandbox only.
After a merge lands, run `.claude/bin/claude-hooks trunk-update` from the main checkout, on the trunk: it fast-forwards the checkout, the trunk's ref and the index to origin's tip with the files taken from the lead's store, so an object a worker planted in the shared repository is not checked out. It refuses, moving nothing, off the trunk, on a local change or an untracked file, on a file the tip would overwrite and when the trunk is not behind the tip; take a refusal to the user.

## The quality check

`.github/workflows/quality.yml` runs on every PR, on its head merged into the base, so a green result no longer rests on the local stamp alone. It runs `claude-hooks check-dashes` against the PR's base, `check-agent-config`, `check-plugins` included, on the merged commit against the base's tip, `claude plugin validate --strict` on the marketplace and each plugin, `claude plugin test` on `lead-board` where it has tests, then, from `.claude/project.env`, `INSTALL_CMD`, `LINT_CMD` on the source files the PR changes, `TYPECHECK_CMD` and `TEST_CMD`; an empty one logs that it was skipped. A PR that changes only `docs/**/*.md` and `README.md` skips those four commands and keeps the other checks, and the job still reports, so a required check never stays pending; narrow that list, in the `Scope` step, if your tests read a file in it. Add your toolchain's setup steps where the workflow marks them, then require the `Quality` check in the trunk's ruleset or branch protection: until then a red run does not block a merge. This repository's trunk does not require branches to be up to date, so two PRs can raise one plugin to the same version and both pass: choose distinct versions by hand (ADR 0001). Like any `pull_request` workflow it runs the PR's own copy, so review a diff to it or to `project.env`.

`.github/workflows/hooks-rs.yml` runs on every PR too and reports `Hooks`. Its `Scope` step runs the crate's format, clippy and tests only when the PR changes `tools/hooks-rs` or a file its tests read; otherwise the job is green without a build. Its `Sandbox (macOS)` job runs the crate's tests on macOS when the PR changes what can turn out otherwise there, by the shorter list in the `Scope` step of the `Sandbox scope` job, which decides on Linux. For any other PR that check passes on Linux with no Mac, and it is red when the scope job gave no answer. `Hooks` waits for neither of those two jobs. A title or description edit runs none of the three jobs: the checks it skips do not take the names `Hooks` and `Sandbox (macOS)`, so they never count as them. When a Mac job ends because GitHub found it no machine, `hooks-rs-rerun.yml` reruns that job, up to attempt 15; it does not rerun a job that had a machine, or a run with another failed job. A rerun cancels no other run, and a rerun Mac job fails when the PR's base changed since its run started. Require `Hooks` and `Sandbox (macOS)` like `Quality`. A PR runs its own copy, so one that edits a `Scope` step, an `if:` or a `Test` step can turn itself green: only reading the diff catches that.

## The review pipeline

Every PR is reviewed in CI by `.github/workflows/claude-code-review.yml`; nothing runs the paid panel by hand.

1. A deterministic preflight (`tools/review`) checks the head, resolves the merge base and decides the mode: a first review is full, a push after it gets an incremental review of the delta. A push that only rebases the PR (the same `git patch-id` against its new merge base, and the old head's `claude-review` status is `success`, posted for this PR) copies that status to the new head, naming the run that copied it, and skips the paid round. So does a push whose delta from the old head (no merge in it) only rewrites the lines of the nits its own round listed (adding no more lines than it removes), when that round listed no important and left no earlier one unresolved. The kept status reads `Verdict kept from <sha>; <count text>`, `<sha>` being the full id of the reviewed head even through several kept pushes. `ready-check` and `board` accept it only when `<sha>` is the newest round's commit, and read the importants count after the last `; `. Anything unclear reviews as usual.
2. The `pr-ci-review` skill orchestrates: it spawns only the `review-*` agents whose area the change touches (`plugins/review/skills/pr-ci-review/SKILL.md` §4), consolidates their findings (after `review-adjudicator`'s second opinion when one is an `important` or two reviewers disagree), and has `review-validator` try to refute each `important`.
3. The model has no write channel. It emits a structured record, and the poster script renders it: each `important` as its own inline comment, at most 5 minors (`REVIEW_MAX_MINORS`) and the refuted findings in collapsed sections of one summary comment, and a `claude-review` commit status on the head.
4. Each run's record lands on the `ci/review-metrics` orphan branch, which the `review-retro` skill reads.

After 5 completed rounds on a PR (the repository variable `REVIEW_MAX_ROUNDS` changes the number) a push skips the paid review and leaves `claude-review` pending; a comment is never held to that budget. With `REVIEW_HOLD_READY_PUSHES="true"` in `.claude/project.env` on the default branch, [a push to a ready PR waits for that comment](how-to/use-the-ci-review.md#hold-each-push-for-a-comment), whatever the budget. With `REVIEW_SMALL_PR_LINES` set in `.claude/project.env` on the default branch, a PR under that many changed lines, lockfiles aside, is not reviewed: its status is a pending `Not reviewed (small)`, which `claude-hooks ready-check` passes while the key is set, and a repository that requires `claude-review` to merge stays blocked on it until a `@claude review` comment. Reviews of one PR queue one at a time, with one waiting: a push that arrives while an `@claude review` run is waiting cancels it with no status or reaction, so post the comment again. A comment steers a round: `@claude review [quick|deep|full] [areas]`. A quick or area-restricted round is partial and leaves the verdict to a full pass; on a head with no `claude-review` status it posts a pending one. With `REVIEW_DISLIKE_LOGINS` set, a listed login's 👎 [rules a finding a false positive](how-to/use-the-ci-review.md#rule-a-finding-a-false-positive). A head the review leaves with no green status can still pass `claude-hooks ready-check` on your own verdict: comment `/approve <full 40-character head id>` on the PR. The round and merge rules (importants block, minors never do, when a PR is ready) are in `plugins/review/skills/pr-ci-review/REVIEW.md`; `/address-review-comments` works the open threads with you deciding each call. `claude-review-base-change.yml` marks a retargeted PR's head pending ([on a public repository, fork and conflicted PRs need an Actions policy](how-to/use-the-ci-review.md#after-a-change-of-base)), and `pr-size.yml` warns at 400 added production lines and fails at 800. It reads the skip keys and the diff attributes (`.gitattributes`) from the base branch, so a change to either counts from the next PR.

`.github/workflows/pr-state-labels.yml` shows in the PR list what each open PR waits on. A draft carries no label; any other PR carries exactly one review label, plus the conflict label when it cannot merge:

| Label | Meaning |
| :--- | :--- |
| `Needs a Review` | no verdict yet from a reviewer with write access or from a `claude-review` status posted for this PR |
| `Changes Requested` | a reviewer requested changes, or the review found an `important` |
| `Approved` | an approval and no changes requested |
| `Needs Conflict Resolution` | merge conflicts with the base |

A draft starts no job, except when a PR becomes one, which strips its labels. To start fewer runs still, delete the workflow's `schedule` trigger, `edited` from its `pull_request` types, or both. Without the schedule, a PR that its own push conflicts keeps its old labels until the next push to the trunk. Without `edited`, a PR retargeted to another base keeps them until its next event or sweep.

The workflow never creates a label and fails while one is missing, so create the four once per repository:

```sh
gh label create "Needs a Review" --color FBCA04
gh label create "Changes Requested" --color D93F0B
gh label create "Approved" --color 0E8A16
gh label create "Needs Conflict Resolution" --color B60205
```

## Releases

A merge publishes nothing: `.github/workflows/release.yml` releases only when you run it on the trunk, from the Actions tab or with one of:

```bash
gh workflow run release.yml --ref main                     # the version counted since the last tag
gh workflow run release.yml --ref main -f version=v1.2.3   # this version instead
```

The run tags the trunk commit it started on and publishes a GitHub release, marked latest, with generated notes and a `claude-hooks` binary per platform, built first so a release never lacks them. The release also carries `SHA256SUMS`, which `setup.sh` and the guards plugin's setup require of every release after v2.0.0, and each binary has a build provenance attestation of `release.yml`. Without the `version` input, `claude-hooks next-version` reads the commit subjects since the last `vX.Y.Z` tag, counting only commits that touch `tools/hooks-rs/` or `release.yml`, the binary's sources: a change to skills or docs alone releases nothing. The binary comes for Linux (x86_64, aarch64) and macOS (arm64, x86_64). The PR title is the squash commit's subject, so it decides the version:

| Since the last tag | Next version |
| :--- | :--- |
| a `type!:` subject or a `BREAKING CHANGE:` footer | major |
| `feat` | minor |
| `fix` or `perf` | patch |
| anything else (`docs`, `chore`, `test`, `refactor`, `ci`, a revert) | no release |

The `version` input (`vX.Y.Z`) sets the number outright, whatever the range holds. The run refuses one that is not `vX.Y.Z` or whose tag exists, and a commit a release tag already contains, so a re-run of an old run cannot publish over a later release. A run from another branch fails. Until a release, a merged change to `tools/hooks-rs` has no binary to fetch, so `setup.sh` builds it with cargo.

Mark a PR that removes or renames a file adopters copy with `!` and say what to do in its body: the generated notes link the PR, and they are the upgrade guide. The trunk name in the workflow's `refs/heads/` check follows `GIT_TRUNK`.

### Template releases

`.github/workflows/template-release.yml` tags the whole template, for the copies that run `claude-hooks template-sync` ([how-to](how-to/sync-template-releases.md)). Run it on the trunk with the version as `template-vX.Y.Z`:

```bash
gh workflow run template-release.yml --ref main -f version=template-v1.3.0
```

The tag is one commit on top of the trunk's, holding the files of `skeleton/` in place of this repository's own docs, so a copy receives blank ones. It ships `.claude/project.env` with `VERIFY_ALLOWED_DOMAINS` empty, and tags nothing where that file does not set the key once, on one line. It pushes the tag and nothing else: no GitHub release or notes, so `releases/latest` stays on the `claude-hooks` binary. It refuses a run from another branch, a version that is not `template-vX.Y.Z` or whose tag exists, a trunk whose `claude-hooks next-version` still has a binary to release, and a crate that changed since the last `vX.Y.Z` tag. Run `release.yml` first in those two cases.

### Plugin releases

A merge that raises a plugin's version tags nothing. `.github/workflows/plugin-tag.yml` tags that release as `<plugin>--vX.Y.Z`, for the projects that [pin the marketplace](how-to/adopt-the-plugins.md#pin-the-marketplace-to-a-plugin-tag). Run it on the trunk after the merge:

```bash
gh workflow run plugin-tag.yml --ref main -f plugin=core
```

It tags the trunk commit that last changed the `version` in that plugin's `plugin.json`, and refuses a run from another branch, a name that is no plugin and a tag that exists. If its `Tag` job fails with `Resource not accessible by integration`, push the tag yourself, with the name and commit the `Check` job printed: `git push origin <sha>:refs/tags/<tag>`.

## Dispatching agents into worktrees

For independent tasks, subagents can run in their own worktree so their edits never collide
with yours:

```
isolation: worktree   # in an agent definition or Agent tool call
```

The agent gets a temporary worktree, does its work, and the worktree is cleaned up if nothing
changed. A rule of thumb for removals: *open a worktree per category; do not bundle unrelated
removals into one PR.*

## Adapting it

The trunk and branch prefix are `GIT_TRUNK` (default `main`) and `WORKTREE_BRANCH_PREFIX`
(default `feature`) in `.claude/project.env`. The worktree commands and `claude-hooks git-safety`
both read them from there, so the helpers and the guard stay in agreement automatically. The loop
above assumes the defaults and an `origin` remote.
