# 0006. Ship the Obsidian vault skill in engineering

- Status: accepted
- Date: 2026-12-23
- Supersedes in part: [0001](0001-ship-the-library-as-plugins.md), `obsidian-vault` in its never-ship rule, and [0004](0004-a-project-is-a-layer-and-releases-are-tagged.md), its rule 4 for that skill

## Context

[0001](0001-ship-the-library-as-plugins.md) keeps eight skills out of every plugin as private to one organization, `obsidian-vault` among them, and [0004](0004-a-project-is-a-layer-and-releases-are-tagged.md) keeps a skill of one person in their repository. This one names no organization, tool or path: the vault comes from the environment. Its author wants it installed from this marketplace, not copied from machine to machine.

## Decision

`engineering` ships `obsidian-vault`, which reads the vault from `OBSIDIAN_VAULT`. The other seven names stay refused, and 0004's rule 4 stands for every other skill.

## Consequences

- Whoever installs `engineering` gets the skill and carries its description in context, with a vault or without one.
- The skill is public: its author's own paths and notes stay out of it.

## Alternatives considered

- **Keep it in the author's `~/.claude/skills/`.** Costs other adopters nothing, but gets no release and needs a copy per machine.
- **A plugin of its own.** Only the people with a vault would carry it, for one more plugin to version and document around one short file.
