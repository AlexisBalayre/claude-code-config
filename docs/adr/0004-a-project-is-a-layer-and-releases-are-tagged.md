# 0004. A project is a layer on this source, and plugin releases are tagged

- Status: accepted, superseded in part by [0006](0006-ship-the-obsidian-vault-skill-in-engineering.md)
- Date: 2026-12-21
- Supersedes in part: [0001](0001-ship-the-library-as-plugins.md), its rule that a release has no tag

## Context

[0001](0001-ship-the-library-as-plugins.md) made the library installable as plugins. It did not say what a project may change, or where a project's own rules live, and a copied skill edited in place drifts from its source. It also tagged no plugin, so a project could take `main` or nothing: the `vX.Y.Z` tags are releases of the `claude-hooks` binary and the `template-vX.Y.Z` tags mark the files a plugin cannot carry.

This is hard to reverse: adopters depend on the plugin names and pin to the tag names.

## Decision

This repository is the **generic source**. A project is a **layer on it**: it installs the plugins, sets its own paths and commands, and adds its own skills, never a patched copy of one of ours.

1. **Set a value before copying a skill.** What varies between projects is a key in `.claude/project.env`, or a file a skill reads: `docs/conventions/`, `docs/glossary.md`, `docs/adr/`.
2. **A same-name override is the listed exception.** A project skill with the name of a plugin skill takes the bare name only. The project lists it with its reason, and keeps it current.
3. **Agents and hooks come from the plugins.** A project changes what they enforce through its docs and `project.env`, since a plugin's namespaced dispatch cannot be overridden (0001, Customization).
4. **A skill of one person or one organization stays in their repository.** 0001's never-ship rule stands.
5. **Releases are tagged.** The `Plugin tag` workflow, run by hand on `main`, tags `<plugin>--vX.Y.Z`, the name `claude plugin tag` gives, on the commit that last changed that plugin's version. A project pins the marketplace to a tag.

## Consequences

- A fix to a shipped skill reaches an adopter by a version raise and one `claude plugin update`, or a pin moved, with no copy step.
- A project cannot patch a plugin skill. It sets a value, writes its own skill, or lists an override.
- A shipped skill stays free of one project's paths and tools, or its plugin names them as keys.
- A pin is on the whole marketplace: one tag fixes every plugin at that commit, each at the version it had there.
- A version nobody ran the workflow for has no tag.
- No ruleset protects the tags, so whoever can push can move one.

## Alternatives considered

- **Each project edits its own copy.** Needs no process, and the copies drift.
- **Tag every plugin on every merge that raises a version.** No step to forget, but a job with write access runs on each push, for tags most projects never pin.
- **`claude plugin tag --push` in CI.** Needs the CLI and a checkout that holds a write token. The workflow creates the ref through the API and runs nothing of the repository with that token.
