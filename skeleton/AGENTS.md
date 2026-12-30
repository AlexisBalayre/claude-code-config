# Project

<!-- TODO(adapt): replace the heading with the project name and write 1-2 sentences on what it is, its stack, and its shape (single package, monorepo, services). /guards:setup-project fills every TODO(adapt). -->

Instructions for AI coding agents, whatever the tool. Tool-specific layers build on this file: Claude Code adds `CLAUDE.md` and `.claude/`.

## Role

<!-- TODO(adapt): the expertise to bring, e.g. "Expert Python / FastAPI engineer working in a strict-convention service". -->

**Core rule:** before creating or modifying code, read 2-3 similar files in the same directory and match their patterns. Follow them exactly.

## Precedence

When two instructions disagree, the higher one wins:

1. The user's word in this session, including an approval a lead session relays and, for the plan, design questions and requested changes of that issue or PR alone, a listed account's reply that `thread read` prints.
2. `AGENTS.md` and `CLAUDE.md`.
3. `docs/conventions/` and the accepted ADRs in `docs/adr/`.
4. Skills.
5. Machine-local notes and memories.

Hooks and `.claude/settings.json` are the mechanical layer under all five. Change a hook only in your own worktree, as a diff in a PR, never to unblock yourself. When a hook or permission blocks you, stop and hand the user the command.

## Conventions

`docs/conventions/` is the source of truth. The conventions for every area covering a file must be in context before you touch it: Claude Code injects them through `.claude/rules/`; other tools read them from this table.

| Area | Paths | Conventions |
| --- | --- | --- |
| Core | any source file | `docs/conventions/core.md` |
| Testing | test files and test directories | `docs/conventions/testing.md` |

<!-- TODO(adapt): add one row per area with its own rules (e.g. API, database, frontend), each with a matching docs/conventions/<area>.md and .claude/rules/<area>-conventions.md. -->

`docs/README.md` (Diátaxis-structured) covers anything outside these areas; shared vocabulary lives in `docs/glossary.md`: a skill that reads or writes a `GLOSSARY.md` uses that file.

## Layout

Topology, components and data flow: `docs/reference/architecture.md`.

## Comments

Comments carry only a non-obvious WHY, in every language. The rule and its example: `docs/conventions/core.md` §Comments.

## Altitude

Build the smallest thing that works; the obligation lives in `docs/conventions/core.md` §Altitude / YAGNI. Before finishing a change that introduced any discretionary construct (new file, helper, wrapper, option, param, interface, generic, or defensive branch), list each one with a keep-or-inline verdict; keep means you can name a second caller or a real WHY. Default to inline/delete. Don't list constructs a convention prescribes, and skip the audit silently when a change added none. Unjustifiable bloat is a `/simplify` candidate.

## Git workflow

- Never work on or push to the trunk (`GIT_TRUNK` in `.claude/project.env`). Pull requests only. The default is `main`.
- Start work with `.claude/bin/claude-hooks worktree-create <name>`, and remove a worktree only with `.claude/bin/claude-hooks worktree-remove <name>`. The first creates `.worktrees/<name>` on `feature/<name>`: never `git checkout -b` in the main worktree. The second keeps a worktree that still holds unpushed work: never `git worktree remove` or `git branch -D` yourself.
- `git branch --show-current` must not be the trunk before committing.

## Key commands

Lint, typecheck, test and install commands live in `.claude/project.env`. Their keys: `LINT_CMD`, `TYPECHECK_CMD`, `TEST_CMD`, `INSTALL_CMD`.

<!-- TODO(adapt): list the commands an agent needs beyond those (dev server, integration tests, codegen, migrations) and any gotcha (services that must be up, env files). -->

- **Before a push:** commit, then run `.claude/bin/claude-hooks verify`. The pre-push hook refuses a tree it has not passed. `verify` runs lint, typecheck and tests on the committed tree and stamps it green; the hook is `claude-hooks pre-push`.
- **Heavy commands** (a whole-repo typecheck or test run outside verify): `.claude/bin/claude-hooks gate-lock <cmd>`, so parallel worktrees take turns instead of starving each other; `GATE_SLOTS` in `.claude/project.env` sets how many run at once (default 1).
- **Formatting and lint:** run the lint command before handing work back.
- **After cloning:** `bash setup.sh` installs the git hooks.
