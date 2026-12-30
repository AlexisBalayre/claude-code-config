# Move a project from copied files to the plugins

For a project that copied this template's skills, agents and hooks before the plugins existed. Once it installs the plugins it has both. A copy that shadows a plugin component leaves both descriptions in context, which costs tokens twice, and a hook wired in both places runs twice. This page lists what to delete and how to check that nothing is left.

A project that has no copy yet starts from the plugins instead: see the plugin READMEs in `plugins/`.

## 1. Install the plugins

Install each plugin you want at project scope. The commands are in the READMEs: [core](../../plugins/core/README.md), [engineering](../../plugins/engineering/README.md), [review](../../plugins/review/README.md) and [guards](../../plugins/guards/README.md). If you installed `pocock@claude-code-config`, uninstall it: the marketplace no longer lists it, and Matt Pocock's own plugin replaces it, as the engineering README says. Install the `guards` binary first: its blocking hooks refuse every call until `.claude/bin/claude-hooks` exists. The plugin's setup script installs it, and the git `pre-commit` and `pre-push` hooks with it; the guards README gives the command. To stay on one release, [pin the marketplace to a plugin tag](adopt-the-plugins.md#pin-the-marketplace-to-a-plugin-tag) before the first install. Pick one installer first (see "The installer" in step 2). If your copy ran its `setup.sh`, delete the git hooks it wrote before you run the plugin's setup script, because that script leaves a hook it did not write alone and reports it as "not ours". A template hook is any `pre-commit` or `pre-push` in the hooks folder (`git rev-parse --git-path hooks`) that lacks the line `# Installed by claude-hooks-setup.` and that your project did not write itself (a hook of a manager such as husky or lefthook stays). The ones `setup.sh` wrote carry `# Installed by setup.sh.` or, in an older copy, `# Installed by scripts/setup.sh`, and sit in `$(git rev-parse --git-common-dir)/hooks`, which is the hooks folder unless `core.hooksPath` moves it. Every version of `setup.sh` wrote such hooks, and none of them checks the binary's hash.

## 2. Delete the local copies

Delete only what a plugin now ships. Your own skills and agents stay. Delete a directory with its files, and a `.md` file by itself. The list follows `.claude-plugin/shipped.txt`, and a test fails when this page and that file disagree.

A copy you edited needs a choice before you delete it ([ADR 0004](../adr/0004-a-project-is-a-layer-and-releases-are-tagged.md)):

- Where your edit is a path or a command, set it in `.claude/project.env` or in a doc the skill reads, and delete your copy.
- Where your skill needs other steps, keep it as an override: list it with its reason in your project's docs. It takes the bare name only, and keeping it current is your work.
- A change to an agent goes in `docs/`, since no project file overrides a namespaced dispatch.
- A skill that carries one repository's or one person's rules stays where it is, under its own name.

### The installer

Every copy holds a second installer for the same binary, `setup.sh`, and `tools/` only where it took the CI review. With the `guards` plugin, its setup script is the installer, so every copy deletes its `setup.sh` (at the root, or under `scripts/` in an older copy), and a copy that took `tools/` deletes the crate too:

| Local path | Replaced by |
| --- | --- |
| `setup.sh` | the plugin's setup script |
| `tools/hooks-rs/` | the pinned release the plugin's setup script installs |

Keeping `setup.sh` has costs. It overwrites the plugin's git hooks with ones that do not check the binary's hash, with no warning. Where the binary is missing, as in a fresh clone, it fetches the latest release, not the plugin's pinned one (or the release `.claude/template.lock` names, in a copy that runs `template-sync`). A copy that took `tools/` also gets the `source-check` warning at every session start when the binary and `tools/hooks-rs` differ, and running `setup.sh` as it says replaces the binary and leaves `.claude/bin/claude-hooks.tag` naming the old pin, which the plugin's [`pin-check`](../../plugins/guards/docs/commands/pin-check.md) takes for the binary's release. A copy without `tools/` whose binary `setup.sh` alone fetched has no tag, so `pin-check` warns at every session start. A project that develops the hooks crate itself keeps both, and does not run the plugin's setup script.

`setup.sh` also did two things the plugin's setup script does not. `bash setup.sh --shortcuts` wrote the `lead` and `workers` shell functions, and from the main checkout it printed the `claudeMdExcludes` line for `.claude/settings.local.json`. Shortcuts you already installed keep working. For a new clone, write the functions by hand (`<repo>/.claude/bin/claude-hooks lead "$@"`, and the same for `workers`) and add `"claudeMdExcludes": ["**/.worktrees/**"]` to `settings.local.json`.

Kept files still tell a reader to run `setup.sh`. Find them and point each at the plugin's setup script:

```bash
grep -rln 'setup\.sh' AGENTS.md CLAUDE.md .claude docs
```

The hits include `AGENTS.md` ("After cloning", which every fresh clone follows: a stale line leaves that clone with unhashed hooks or a failing command), `.claude/README.md`, `.claude/hooks/README.md`, `.claude/hooks/commands/source-check.md` and `docs/workflow.md`. The binary's own messages (the `worktree-create` and `main` ones) still say `bash setup.sh`, and this page cannot change them: read them as the plugin's setup script.

Deleting `tools/hooks-rs/` also breaks each workflow step that builds the crate or runs its build output (`tools/hooks-rs/target/...`), in `.github/workflows/quality.yml`, `pr-size.yml` and `hooks-rs.yml` (and `release.yml`, `plugin-release-check.yml` and `template-release.yml`, if you took them). `hooks-rs.yml`, `hooks-rs-rerun.yml`, which reruns its Mac job, and the two release workflows only serve the crate, and `template-release.yml` tags releases of this template, so delete all five. If `Hooks` or `Sandbox (macOS)` is a required check, remove it from the ruleset first, or every PR waits on it for good. Apply one rule to every other step of that kind, in `quality.yml` (`Build claude-hooks`, then `Dashes` and `Agent config`, which run its output) and in `pr-size.yml` (`Build`, then `Count production lines`):

- Drop the build step and every step that runs `tools/hooks-rs/target/...`. `pr-size.yml` is then empty, so delete it; it is no required check. `quality.yml` stays with your own install, lint, typecheck and test steps, and its job keeps the name `Quality`, so a required check still reports. In CI, the dashes, agent-config and plugin-version checks no longer run.
- Or install the pinned binary and point each step at `.claude/bin/claude-hooks`. Replace the build step with a step that checks out the repository that publishes the plugin, at the ref your developers install it from, and runs its `plugins/guards/scripts/claude-hooks-setup` from your workspace root: the script reads the `PIN` next to it, so it cannot run from a bare download. Both workflows keep their job names and their checks, against the same binary your developers run.

### core

| Local path | Replaced by |
| --- | --- |
| `.claude/skills/address-review-comments/` | `core:address-review-comments` |
| `.claude/skills/file-ticket/` | `core:file-ticket` |
| `.claude/skills/pr-description/` | `core:pr-description` |
| `.claude/skills/resolve-merge-conflicts/` | `core:resolve-merge-conflicts` |
| `.claude/agents/architecture-explainer.md` | `core:architecture-explainer` |
| `.claude/agents/convention-checker.md` | `core:convention-checker` |
| `.claude/agents/migration-reviewer.md` | `core:migration-reviewer` |
| `.claude/agents/security-reviewer.md` | `core:security-reviewer` |

### engineering

| Local path | Replaced by |
| --- | --- |
| `.claude/skills/writing-for-agents/` | `engineering:house-writing-rules`, which builds on `mattpocock-skills:writing-for-agents` |
| `.claude/skills/obsidian-vault/` | `engineering:obsidian-vault`; set `OBSIDIAN_VAULT` in the shell or in the settings `env` |

### review

| Local path | Replaced by |
| --- | --- |
| `.claude/skills/pr-ci-review/` | `review:pr-ci-review` |
| `.claude/skills/bugs-hunt/` | `review:bugs-hunt` |
| `.claude/skills/review-retro/` | `review:review-retro` |
| `.claude/agents/review-correctness.md` | `review:review-correctness` |
| `.claude/agents/review-perf.md` | `review:review-perf` |
| `.claude/agents/review-qa.md` | `review:review-qa` |
| `.claude/agents/review-quality.md` | `review:review-quality` |
| `.claude/agents/review-requirements.md` | `review:review-requirements` |
| `.claude/agents/review-security.md` | `review:review-security` |
| `.claude/agents/review-simplicity.md` | `review:review-simplicity` |
| `.claude/agents/review-validator.md` | `review:review-validator` |
| `.claude/agents/review-adjudicator.md` | `review:review-adjudicator` |

### guards

| Local path | Replaced by |
| --- | --- |
| `.claude/skills/ci-and-agent-config/` | `guards:ci-and-agent-config` |
| `.claude/skills/lead/` | `guards:lead` |
| `.claude/skills/adapt-to-project/` | `guards:setup-project` |
| `.claude/agents/comment-pruner.md` | `guards:comment-pruner` |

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
| SessionStart | none | `pin-check` |
| SessionStart | `compact` | `post-compact-state` |

No project's settings held `pin-check`: the plugin alone runs it.

A copy made before the Rust binary wires each hook as `"$CLAUDE_PROJECT_DIR"/.claude/hooks/<name>.sh`. Drop those entries by the same names, and delete the `.sh` script of each from `.claude/hooks/`.

Keep the rest. A plugin cannot carry `.github/workflows/`, permissions, the sandbox, `env`, `statusLine`, `.claude/project.env`, `docs/conventions/` and `.claude/rules/`. A hook of your own that is not in the table stays as well.

## 4. Check that nothing runs twice

1. `/plugin`: each plugin you installed shows as enabled, at project scope.
2. `/hooks`: each hook in the table above is listed once, from the plugin, and none from `.claude/settings.json`.
3. The skill and agent listing (`/skills`, `/agents`): each shipped name appears once, with its plugin prefix. A bare name beside a prefixed one is a copy you left behind.
4. The git hooks: `pre-commit` and `pre-push` in the hooks folder (`git rev-parse --git-path hooks`) each carry the line `# Installed by claude-hooks-setup.`. A hook without it is a template hook (step 1): delete it and run the plugin's setup script again, unless you wrote it yourself.
5. A search for leftovers:

   ```bash
   ls .claude/skills .claude/agents .claude/hooks
   grep -nE "claude-hooks|\.claude/hooks/" .claude/settings.json
   ```

   The first lists only your own skills and agents, and no `.sh` script of a dropped hook. The second shows no hook from the table: it still matches the `statusLine` command and the `permissions` entries you kept.

## 5. Record the move

Paste the output of step 4, taken before the deletions and after, in the PR that makes the move, so a reviewer sees the listing shrink to your own components.
