# 0003. Install Matt Pocock's own plugin at a tag

- Status: accepted
- Date: 2026-12-21
- Supersedes: [0002](0002-offer-third-party-skills-pinned-to-a-commit.md)

## Context

[0002](0002-offer-third-party-skills-pinned-to-a-commit.md) offered eleven of Matt Pocock's skills through an entry of this marketplace, `pocock`, so that none competed with a skill kept here. That list is ours to maintain, an adopter gets upstream's work only when we move it, and the project this template now serves wants the whole plugin.

## Decision

Projects add upstream's marketplace, `mattpocock/skills`, pinned to a release tag, and enable its `mattpocock-skills` plugin. This marketplace drops the `pocock` entry. `.claude/settings.json` carries both, and moving the tag is a commit.

No skill may exist twice: `check-plugins` refuses a skill or agent name held by two of this repository's plugins, or by one of them and `.claude/`. A skill of ours that would compete with an upstream one is dropped or renamed. The writing skill keeps only this template's house rules, under the name `house-writing-rules`, and sends the reader to upstream's for the rest.

With the `pocock` entry gone, every marketplace entry is a folder of this repository: `check-plugins` refuses a remote one. `ci-and-agent-config` and `review-retro`, which [0001](0001-ship-the-library-as-plugins.md) kept in `.claude/skills/`, ship in `guards` and `review`.

## Consequences

- An install gets every upstream skill, among them those 0002 left out (its setup skill, its ticket and spec flow, `pr`, `code-review`), and their descriptions load into each session.
- A tag can be moved by its owner, where a `sha` cannot. Whoever moves the tag reads the upstream change first, as under 0002.
- `check-plugins` sees nothing of upstream's names, so a clash with a later upstream skill shows only when a tag is moved.
- A project that installed `pocock@claude-code-config` loses it and installs upstream's plugin instead.

## Alternatives considered

- **Keep the `pocock` entry.** Rejected: a second list of upstream's skills to keep current.
- **Track upstream's default branch.** Rejected: new text would reach sessions with nobody having read it.
