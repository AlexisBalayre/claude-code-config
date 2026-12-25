# 0007. Set a project up from the installed plugins, not from a copy of the template

- Status: accepted
- Date: 2026-12-25
- Supersedes in part: [0001](0001-ship-the-library-as-plugins.md), that adopters copy or write the project files by hand, and [0005](0005-claude-holds-what-a-plugin-cannot-carry.md), that its folder is copied into each adopter and that `/core:adapt-to-project` writes the review manifest

## Context

The plugins carry the skills, agents and hooks ([0001](0001-ship-the-library-as-plugins.md)). The files they cannot carry still came from `cp -R`: `.claude/`, `docs/`, `setup.sh`, two plugin folders (`guards`, for the worker templates the crate builds in, and `lead-board`, for the lead's board), and this repository's own settings, docs and history with them. A project then held a second source for what the plugins ship. `claude-hooks init` now creates the files a project needs, the released binary carries the worker templates and finds a worker's plugins among the installed ones, Claude Code loads the installed board, and the CI review is called as a reusable workflow.

Removing the copy path is hard to reverse: the Quickstart and the skill that filled a copy go.

## Decision

A repository is set up by installing the plugins and running `/guards:setup-project`. The skill prints the command that fetches the binary, for the user's terminal, then runs `claude-hooks init`, fills what it created from the code and the user's answers, and writes the protective rules to `.claude/settings.json` itself, which the user accepts in Claude Code's permission prompt. `init` prints the `claudeMdExcludes` line and the `lead` and `workers` shell functions. The functions are for the user to paste; the skill writes the line only into a `.claude/settings.local.json` the user asked it for. There is no copy path: `core:adapt-to-project` is removed, and the README offers no template copy.

The skill is in `guards`, not `core`: it runs the binary `guards` pins.

## Consequences

What a project loses against a copy:

- The lead has no PR board unless `lead-board` is installed.
- The `lead` and `workers` shell functions are pasted by hand: `init` writes no shortcuts file.
- `core` without `guards` has no set-up skill.
- A sandbox that denies writes to `.git` stops commits, worktrees and `verify` in a session in the main checkout. `init --sandbox` asks for one, so a repository with a lead leaves it out. Without it, the `Edit(/.git)` deny rules still feed the sandbox's write denies, so where the sandbox is on for another reason a sandboxed commit can fail.
- The status line is set only when the user asks the skill for it.

Existing copies keep working and keep `claude-hooks template-sync` and the `template-vX.Y.Z` tags; what a release syncs into one may name a skill that older pinned plugins lack. Nothing of either is removed here.

Nothing tests the skill's prose or what Claude Code enforces: the tests cover `init` and the binary.

## Alternatives considered

- **Keep both paths.** Two sources of the same files, and every change to the setup is made twice.
- **The binary writes `settings.json`.** A change to permissions would reach the disk with no prompt that shows it.
- **The skill fetches the binary.** A session would run a download outside the user's sight, and the blocking hooks refuse its Bash calls until the binary is there.
