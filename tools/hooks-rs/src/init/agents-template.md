# Project

Instructions for AI coding agents, whatever the tool.

**Core rule:** before creating or modifying code, read 2-3 similar files in the same directory and match their patterns.

## Conventions

`docs/conventions/` is the source of truth. The conventions for every area covering a file must be in context before you touch it: Claude Code injects them through `.claude/rules/`; other tools read them from this table.

| Area | Paths | Conventions |
| --- | --- | --- |
| Core | any source file | `docs/conventions/core.md` |
| Testing | test files and test directories | `docs/conventions/testing.md` |

## Git workflow

- Never work on or push to the trunk (`GIT_TRUNK` in `.claude/project.env`). Pull requests only.
- Start work with `.claude/bin/claude-hooks worktree-create <name>`, and remove a worktree only with `.claude/bin/claude-hooks worktree-remove <name>`.
- Before a push: commit, then run `.claude/bin/claude-hooks verify`. The pre-push hook refuses a tree it has not passed.

## Key commands

Lint, typecheck, test and install commands live in `.claude/project.env`.
