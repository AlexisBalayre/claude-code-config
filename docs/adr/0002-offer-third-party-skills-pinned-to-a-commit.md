# 0002. Offer chosen third-party skills as a plugin pinned to a commit

- Status: superseded by [0003](0003-install-matt-pococks-plugin-at-a-tag.md)
- Date: 2026-12-13

## Context

The docs sent adopters to the full `mattpocock-skills` plugin, which loads skills that compete with what this repository ships (`pr`, `code-review`, `writing-for-agents`) or that need that repository's setup skill. This adds to [0001](0001-ship-the-library-as-plugins.md), where every plugin lives in `plugins/<name>/` and sets its own version.

Adopters install a plugin by name, so dropping or renaming it later breaks their setup.

## Decision

The marketplace offers `pocock`: a `git-subdir` entry for `mattpocock/skills` at one `sha`, `strict: false`, that lists each skill it takes. Nothing is copied into this repository, and the entry has no folder under `plugins/`, no version and no line in `.claude-plugin/shipped.txt`: the entry itself is the list that shows in a diff.

A skill is in only if nothing here already does the job and it works without the upstream setup skill.

`check-plugins` holds a remote entry to a name no other entry has, `strict: false`, a `git-subdir` source over `https` with a full `sha` and no `ref`, and a source `path` and `./` skill paths made of plain folder names, none of them a never-ship name. Each skill path names one skill folder: the check reads only the names written, so a path to a folder of skills would bring in names it never sees.

## Consequences

- New upstream versions arrive only when a commit here moves the `sha`. Whoever moves it reads the whole upstream change under `path` first, not only the listed skills: nothing here checks the files it fetches, `wizard` and `diagnosing-bugs` ship shell scripts, and a `hooks/hooks.json` or `.mcp.json` at that root would load too and run outside the sandbox.
- An install needs both this repository and the upstream one.
- With no `version`, Claude Code takes the commit as the version (documentation), so a change to the skill list alone may not reach an install until the `sha` moves. Not tried.

## Alternatives considered

- **The full upstream plugin.** Rejected: it competes with skills shipped here and costs more context.
- **Copies in `plugins/`.** Rejected: the copies drift, and each upstream release becomes a manual merge.
