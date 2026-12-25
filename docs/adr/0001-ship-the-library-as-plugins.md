# 0001. Ship the library as plugins from this repository

- Status: accepted, superseded in part by [0003](0003-install-matt-pococks-plugin-at-a-tag.md), [0004](0004-a-project-is-a-layer-and-releases-are-tagged.md), [0006](0006-ship-the-obsidian-vault-skill-in-engineering.md) and [0007](0007-set-a-project-up-from-the-installed-plugins.md)
- Date: 2026-12-04

## Context

Other repositories should reuse this template's skills, review agents and hooks without re-copying them, pick up new versions, and load only the parts they need. A plugin is the only unit a project can turn on or off: `skillOverrides` does not apply to plugin skills.

This is hard to reverse. Adopters install a plugin by name, its components become namespaced (`core:pr-description`, `review:review-security`), and a release reaches them without a copy step.

The facts below come from the live runs in this ADR, from this repository's code, and from Claude Code's documentation. A claim that rests on documentation alone says so.

## Decision

### The split

The marketplace is `claude-code-config` (`.claude-plugin/marketplace.json`), and each plugin lives in `plugins/<name>/`.

| Plugin | Contents | State |
| --- | --- | --- |
| `core` | `pr-description`, `file-ticket`, `address-review-comments`, `resolve-merge-conflicts`, and the agents `architecture-explainer`, `convention-checker`, `security-reviewer`, `migration-reviewer` | built (#150) |
| `review` | the `pr-ci-review` and `bugs-hunt` skills, seven reviewers, an adjudicator and a validator | built (#262, #283) |
| `guards` | the session hooks, `guards:comment-pruner` and `PIN`, the binary tag | built (#303) |

`review` is separate so that only a project that wants the multi-agent review pays for its context. `guards` is the part that blocks tool calls and needs the `claude-hooks` binary; the other two are advice only. `review` is the single source of the review: this repository's own CI and its workers' local review load it too (see Self-consumption).

**Not shipped.** `writing-for-agents` is dropped in favour of the external one the user chose. `ci-and-agent-config` and `review-retro` serve this repository only and stay in `.claude/skills/`.

**Never-ship rule.** Eight skills stay private to one organization and are in no plugin: `fix-sonar`, `fix-wiz`, `wiz`, `obsidian-vault`, `daily-note`, `to-issues`, `to-epic`, `backfill-issues`. `check-plugins` fails when one of those names is a skill, agent or command under `plugins/`, and compares what ships with the explicit list in `.claude-plugin/shipped.txt`, so every new component is a visible diff.

**What a plugin cannot carry.** Git hooks, GitHub workflows, `.claude/project.env`, `docs/conventions/`, `.claude/rules/`, permissions, sandbox settings and `env` are project files, so adopters copy or write them. Files outside a plugin's directory do not load, and an installed plugin is a copy in a cache.

### Customization

1. `.claude/project.env` holds the commands, patterns and trunk. It is the primary mechanism, and the binary reads it per project.
2. `docs/conventions/`, `docs/glossary.md`, `docs/adr/` and `docs/explanation/security-model.md` are read by the skills and agents. This is how a project changes what a plugin agent enforces.
3. `enabledPlugins` chooses the plugins per project.
4. A project file with the same name as a plugin component adds to it and never patches it. A project skill or agent and a plugin one of the same name coexist (see the live runs), so a project file overrides only a caller that uses the bare name. A plugin skill that dispatches `review:review-security` cannot be overridden by a project file: customize through item 2.

**`userConfig` is not used.** Project and local plugin settings are ignored for it, so a value would be per person rather than per project (documentation). An option left unset stays as the literal `${user_config.<name>}` in skill text even when the manifest gives a default (live run).

### Release

- Each plugin sets its own semver in `plugin.json`. `check-plugins` fails a PR that changes `plugins/<p>/` (its `docs/` pages excepted) without raising that version above the base branch's. CI also runs `claude plugin validate --strict` on the marketplace and on each plugin.
- A merge to `main` is the release for skills and agents: there is no tag and no extra job. A `<name>--vX.Y.Z` tag is added only if a plugin comes to depend on another by version.
- The check compares with the base branch's tip, not the merge base. Two PRs that raise one plugin to the same version merge without a conflict, and the second change would then reach nobody, so the check must see the other PR's bump. It sees it only if the other PR merged before this PR's check ran: a check that ran green earlier stays stale unless the trunk's ruleset requires up-to-date branches. The maintainer dropped that rule on purpose: the ruleset requires the `Quality` check with `strict_required_status_checks_policy` false. Choosing distinct versions is therefore a manual rule, and the second PR to merge re-checks its version. The miss is now detected after merge: `plugin-release-check.yml` runs `check-plugins` on each push to `main` that touches a plugin, against the trunk before the push, and fails naming the plugin, as a signal for a manual follow-up bump and not a gate.
- The `claude-hooks` binary releases separately, as `vX.Y.Z` with macOS and Linux assets, and only when the binary's source changes (#249).
- The files a plugin cannot carry are tagged as a whole, `template-vX.Y.Z`, by a workflow run by hand that publishes no release. `claude-hooks template-sync <tag>` merges one into a copy and pins in `.claude/template.lock` the binary release the tag contains (#392).
- Each plugin has an install line: `claude plugin install <plugin>@claude-code-config --marketplace AlexisBalayre/claude-code-config --scope project`. It is built from the CLI's help text and has not been run (see the open runs).
- A team checks `extraKnownMarketplaces` (with `autoUpdate`) and `enabledPlugins` into the project. Auto-update is off by default for third-party marketplaces and runs in interactive sessions (documentation). Headless `-p` use runs `claude plugin update` explicitly.
- An adopter who wants to review a release first pins the marketplace with `#<tag>` or leaves auto-update off.

### Self-consumption

This repository uses its own plugins and keeps no second copy.

- The CI review writes the default branch's `plugins/review` into the runner's temp directory with `git archive`, makes it read-only and loads it with `--plugin-dir`. A PR therefore cannot change the reviewer that judges it. The prompt is `/review:pr-ci-review`. The managed permission lock is unchanged.
- `worker-launch` passes `--plugin-dir` for `plugins/review` and `plugins/core` in the main checkout, so a worker's local review and its `core` skills load from the same source.
- Its hooks stay in `.claude/settings.json`, since this repository builds the binary from source. `guards` is for adopters.

## The live runs

Claude Code 2.1.332 throughout.

| Run | Setup | Result | State |
| --- | --- | --- | --- |
| A project skill or agent with the same name as a plugin one | A local lab with an empty HOME and config, a stand-in model server | Both appear in the listing (`probe` and `core:probe`). The bare skill name gives the project's, the namespaced one the plugin's. A plugin-only skill resolves by its bare name. The bare agent name gives the project's, the namespaced one the plugin's, and a plugin-only agent called by its bare name fails with `Agent type 'solo-agent' not found`. | done |
| Plugin auto-update | The same lab, a git marketplace served over HTTP, `autoUpdate` on | A short `-p` turn did not update. One interactive session updated the versioned plugin after 81 s, and an unversioned plugin to the new commit. A commit that changes a versioned plugin without raising its version updates nobody, and a commit outside both plugins updates the unversioned one. The next launch loaded the new version. | done; `autoUpdate` was set in two places, so neither alone is shown to be enough |
| Plugin agents inside the CI review action | A private scratch repository, the same pinned action and managed settings as this workflow, and a `--plugin-dir` copy outside the checkout | The namespaced dispatch worked and the agent read a file under the plugin. A bare name failed with "not found". The Read needed no extra allow rule and `permission_denials` was empty. | done for `--plugin-dir`; the action's `plugin_marketplaces` input could not be tried on a private repository and is not used |
| This workflow with the plugin loaded | The workflow after #283: the default branch's `plugins/review` through `--plugin-dir`, on a real PR (#289, run 47380490845); the preflight had skipped #283's own run | The "Set the review plugin aside" and "Run Claude Code Review" steps succeeded and the review was posted | done |
| `--scope project` install, and checked-in `enabledPlugins` with `autoUpdate` on a second clone, with the trust dialog | needs a real clone, because the lab sandbox cannot write `.claude/settings*.json` | none yet | open (R3) |
| The one-line install above | as the row above | none yet | open |

The `guards` design that shipped (#303) is accepted:

- Each hook entry runs `.claude/bin/claude-hooks` in the project. The entries that block (`git-safety`, `push-gate`, `frozen-paths`, `protect-generated`, `validate-file-naming`) set `onFailure: block`, so a missing binary refuses the call instead of letting it through.
- `plugins/guards/PIN` records the binary release tag the hook commands are written for. A test checks them against that tag, and nothing installs or checks the binary when a hook runs.
- Install at project scope only: at user scope every repository would run its own `.claude/bin/claude-hooks`. This is advice, since the plugin cannot enforce it.

`setup.sh` prints the `claudeMdExcludes` line (#306, was #291).

## Consequences

- A project can turn each plugin on or off and gets a new version on a merge to `main`, with no copy step.
- Components are namespaced. A caller that dispatches an agent must use the namespaced name, since a bare agent name does not resolve from a plugin.
- A project file cannot override a namespaced dispatch. Customization goes through `project.env` and `docs/`.
- Every PR that changes a plugin must raise its version, and two open PRs on one plugin must pick different versions, by hand, because the trunk does not require up-to-date branches.
- With auto-update on, an adopter runs new plugin code from `main`. Pinning with `#<tag>` is the way out.
- Adopters of `review` need their own CI workflow and the sandbox setup: a plugin carries neither.
- A shadowing project copy leaves both descriptions in context, so it costs tokens twice.

## Alternatives considered

- **No version field.** Needs no CI check, but every commit in the repository would update every plugin, including commits outside both.
- **`userConfig` for per-project settings.** Rejected: values are per person, and an unset option leaves a literal placeholder in skill text.
- **A second copy of the plugins for this repository's own use.** Rejected: the copies drift, and a held byte-identical copy (#262) was only a step to the single source (#283).
