# 0005. `.claude/` holds only what a plugin cannot carry

- Status: accepted, superseded in part by [0007](0007-set-a-project-up-from-the-installed-plugins.md)
- Date: 2026-12-21

## Context

`.claude/` once held this template's skills, agents, hooks and their docs. The plugins carry them now ([0001](0001-ship-the-library-as-plugins.md), [0003](0003-install-matt-pococks-plugin-at-a-tag.md)), and whatever stays in the folder is copied into each adopter, where it can exist a second time beside the plugin.

## Decision

This repository tracks five files under `.claude/`: `settings.json`, `project.env`, `rules/README.md`, `rules/core-conventions.md` and `rules/testing-conventions.md`. [The `.claude/` directory](../explanation/claude-directory.md) gives the reason no plugin can carry each one. Everything else lives in a plugin or outside the folder.

A new file there needs such a reason: it gets a row in that table and a line in the test that lists the five (`tools/hooks-rs/tests/guards_plugin.rs`).

A project may hold more: its own skills and agents, `spot-checks.tsv`, `worker/` templates and a `review-manifest.md`. The template ships none of them.

## Consequences

- A skill, an agent or a hook has one source, and this repository installs it as any project does.
- The architecture page is `docs/explanation/claude-directory.md`, and `/core:adapt-to-project` writes the review manifest of a project that has review rules.
- `claude-hooks template-sync` removes a copy's `.claude/README.md` and `.claude/review-manifest.md` when nobody edited them, and keeps an edited one.

## Alternatives considered

- **A pointer file at `.claude/README.md`.** A reader of the folder finds the page, at the cost of a sixth file that says nothing.
- **Keep the empty review manifest as a slot to fill.** A file with a heading and comments alone counts as no manifest, so the slot did nothing until filled, and `/core:adapt-to-project` can write it then.
