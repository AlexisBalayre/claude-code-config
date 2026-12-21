# 0003. Install Matt Pocock's own plugin at a tag

- Status: accepted
- Date: 2026-12-21
- Supersedes: [0002](0002-offer-third-party-skills-pinned-to-a-commit.md), and in part [0001](0001-ship-the-library-as-plugins.md)

## Context

[0002](0002-offer-third-party-skills-pinned-to-a-commit.md) offered eleven of Matt Pocock's skills through an entry of this marketplace, `pocock`, so that none competed with a skill kept here. That list is ours to maintain, an adopter gets upstream's work only when we move it, and the project this template now serves wants the whole plugin.

## Decision

Projects add upstream's marketplace, `mattpocock/skills`, pinned to a release tag, and enable its `mattpocock-skills` plugin. This marketplace drops the `pocock` entry. `.claude/settings.json` carries both, and moving the tag is a commit.

No skill may exist twice: `check-plugins` refuses a skill or agent name held by two of this repository's plugins, or by one of them and `.claude/`. A skill of ours that would compete with an upstream one is dropped or renamed. The writing skill keeps only this template's house rules, under the name `house-writing-rules`, and sends the reader to upstream's for the rest.

With the `pocock` entry gone, every marketplace entry is a folder of this repository: `check-plugins` refuses a remote one.

Three points of [0001](0001-ship-the-library-as-plugins.md) no longer hold:

- `ci-and-agent-config` and `review-retro`, which it kept in `.claude/skills/`, ship in `guards` and `review`.
- This repository takes its hooks from `guards`, not from `.claude/settings.json`, so they are wired in one place for it and for its adopters.
- The install line takes the plugin's bare name, `claude plugin install <plugin> --marketplace AlexisBalayre/claude-code-config`: `<plugin>@claude-code-config` is refused beside `--marketplace`.

## Consequences

- An install gets every upstream skill, among them those 0002 left out (its setup skill, its ticket and spec flow, `pr`, `code-review`), and their descriptions load into each session.
- A tag can be moved by its owner, where a `sha` cannot. Whoever moves the tag reads the upstream change first, as under 0002.
- `check-plugins` sees nothing of upstream's names, so a clash with a later upstream skill shows only when a tag is moved.
- A project that installed `pocock@claude-code-config` loses it and installs upstream's plugin instead.
- A clone runs no hook until its plugins are installed: `bash setup.sh --plugins`, which `setup.sh` names while they are enabled.

## Alternatives considered

- **Keep the `pocock` entry.** Rejected: a second list of upstream's skills to keep current.
- **Track upstream's default branch.** Rejected: new text would reach sessions with nobody having read it.
