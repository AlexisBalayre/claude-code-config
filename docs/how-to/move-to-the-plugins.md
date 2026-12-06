# Move a project from copied files to the plugins

For a project that copied this template's skills, agents and hooks before the plugins existed. Once it installs the plugins it has both. A copy that shadows a plugin component leaves both descriptions in context, which costs tokens twice, and a hook wired in both places runs twice. This page lists what to delete and how to check that nothing is left.

A project that has no copy yet starts from the plugins instead: see the plugin READMEs in `plugins/`.

## 1. Install the plugins

Install each plugin you want at project scope. The commands are in the READMEs: [core](../../plugins/core/README.md), [review](../../plugins/review/README.md) and [guards](../../plugins/guards/README.md). Install the `guards` binary first: its blocking hooks refuse every call until `.claude/bin/claude-hooks` exists. The plugin's setup script installs it, and the git `pre-commit` and `pre-push` hooks with it; the guards README gives the command. Pick one installer first (see "The installer" in step 2), and if your copy ran `setup.sh`, delete its git hooks before you run the plugin's setup script: that script leaves a hook it did not write alone, and the ones `setup.sh` wrote carry the line `# Installed by setup.sh.`, run the binary with no hash check, and sit in `$(git rev-parse --git-common-dir)/hooks`, or in the folder `core.hooksPath` names.

## 2. Delete the local copies

Delete only what a plugin now ships. Your own skills and agents stay. Delete a directory with its files, and a `.md` file by itself. The list follows `.claude-plugin/shipped.txt`, and a test fails when this page and that file disagree.

### The installer

A copy that took `tools/` holds a second installer for the same binary. With the `guards` plugin, its setup script is the installer, so delete the copy's:

| Local path | Replaced by |
| --- | --- |
| `tools/hooks-rs/` | the pinned release the plugin's setup script installs |
| `setup.sh` | the plugin's setup script |

Keeping both has costs. `source-check` compares the binary with the project's `tools/hooks-rs` and warns at every session start when they differ. Running `setup.sh` as that warning says can replace the binary with a release or a build of that copy, leaves `.claude/bin/claude-hooks.tag` naming the old pin, and overwrites the plugin's git hooks with ones that do not check the binary's hash. A project that develops the hooks crate itself keeps both, and does not run the plugin's setup script.

Deleting `tools/hooks-rs/` also breaks each workflow that builds the crate in place: `.github/workflows/quality.yml`, `pr-size.yml` and `hooks-rs.yml` (and `release.yml` and `plugin-release-check.yml`, if you took them). Delete those workflows or drop their crate steps in the same change.

### core

| Local path | Replaced by |
| --- | --- |
| `.claude/skills/address-review-comments/` | `core:address-review-comments` |
| `.claude/skills/pr-description/` | `core:pr-description` |
| `.claude/skills/resolve-merge-conflicts/` | `core:resolve-merge-conflicts` |
| `.claude/agents/architecture-explainer.md` | `core:architecture-explainer` |
| `.claude/agents/convention-checker.md` | `core:convention-checker` |
| `.claude/agents/migration-reviewer.md` | `core:migration-reviewer` |
| `.claude/agents/security-reviewer.md` | `core:security-reviewer` |

### review

| Local path | Replaced by |
| --- | --- |
| `.claude/skills/pr-ci-review/` | `review:pr-ci-review` |
| `.claude/agents/review-correctness.md` | `review:review-correctness` |
| `.claude/agents/review-perf.md` | `review:review-perf` |
| `.claude/agents/review-qa.md` | `review:review-qa` |
| `.claude/agents/review-quality.md` | `review:review-quality` |
| `.claude/agents/review-requirements.md` | `review:review-requirements` |
| `.claude/agents/review-security.md` | `review:review-security` |
| `.claude/agents/review-simplicity.md` | `review:review-simplicity` |
| `.claude/agents/review-validator.md` | `review:review-validator` |

### guards

| Local path | Replaced by |
| --- | --- |
| `.claude/agents/comment-pruner.md` | `guards:comment-pruner` |

The pinned `comment-pruner` hook still tells the session to dispatch the bare name `comment-pruner`, which stops resolving once this file is gone. Dispatch `guards:comment-pruner` yourself until a later pin prints it, as the [guards README](../../plugins/guards/README.md) says.

## 3. Drop the hook entries from the settings

Remove these commands from the `hooks` object of `.claude/settings.json`, where each is written `"$CLAUDE_PROJECT_DIR"/.claude/bin/claude-hooks <name>`. The `guards` plugin runs the same ones. Drop a matcher block that is left empty.

| Event | Matcher | Hook to drop |
| --- | --- | --- |
| Stop | none | `quality-checks` |
| Stop | none | `convention-spot-check` |
| Stop | none | `comment-pruner` |
| PreToolUse | `Bash` | `git-safety` |
| PreToolUse | `Bash` | `push-gate` |
| PreToolUse | `Edit\|Write\|NotebookEdit` | `frozen-paths` |
| PreToolUse | `Edit\|Write` | `protect-generated` |
| PreToolUse | `Write` | `validate-file-naming` |
| PostToolUse | none | `tool-result-size` |
| SessionStart | none | `source-check` |
| SessionStart | `compact` | `post-compact-state` |

A copy made before the Rust binary wires each hook as `"$CLAUDE_PROJECT_DIR"/.claude/hooks/<name>.sh`. Drop those entries by the same names, and delete the `.sh` script of each from `.claude/hooks/`.

Keep the rest. A plugin cannot carry `.github/workflows/`, permissions, the sandbox, `env`, `statusLine`, `.claude/project.env`, `docs/conventions/` and `.claude/rules/`. A hook of your own that is not in the table stays as well.

## 4. Check that nothing runs twice

1. `/plugin`: each plugin you installed shows as enabled, at project scope.
2. `/hooks`: each hook in the table above is listed once, from the plugin, and none from `.claude/settings.json`.
3. The skill and agent listing (`/skills`, `/agents`): each shipped name appears once, with its plugin prefix. A bare name beside a prefixed one is a copy you left behind.
4. The git hooks: `pre-commit` and `pre-push` in the hooks folder (`git rev-parse --git-path hooks`) each carry the line `# Installed by claude-hooks-setup.`, and none carries `# Installed by setup.sh.`.
5. A search for leftovers:

   ```bash
   ls .claude/skills .claude/agents .claude/hooks
   grep -nE "claude-hooks|\.claude/hooks/" .claude/settings.json
   ```

   The first lists only your own skills and agents, and no `.sh` script of a dropped hook. The second shows no hook from the table: it still matches the `statusLine` command and the `permissions` entries you kept.

## 5. Record the move

Paste the output of step 4, taken before the deletions and after, in the PR that makes the move, so a reviewer sees the listing shrink to your own components.
