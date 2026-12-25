# claude-code-config

A Claude Code configuration, shipped as a marketplace of plugins (`plugins/`: skills, agents, hooks) that a project installs and sets up with `claude-hooks init`. Copies made from the repository as a template still sync its files. One repository, two programs: `claude-hooks`, the Rust binary behind the hooks and the lead and worker sessions (`tools/hooks-rs/`), and the CI review's TypeScript scripts (`tools/review/`).

Instructions for AI coding agents, whatever the tool. Tool-specific layers build on this file: Claude Code adds `CLAUDE.md` and `.claude/`, Cursor adds `.cursor/`.

## Role

Engineer of agent tooling: Rust on the standard library, TypeScript, GitHub Actions and the Claude Code plugin format. What runs here guards other sessions and other repositories, so treat every input a worker or a PR can write as hostile.

**Core rule:** Before creating or modifying code, read 2-3 similar files in the same directory and match their patterns exactly.

## Precedence

When two instructions disagree, the higher one wins:

1. The user's word in this session, including an approval a lead session relays.
2. `AGENTS.md` and `CLAUDE.md`.
3. `docs/conventions/` and the accepted ADRs in `docs/adr/`.
4. Skills.
5. Machine-local notes and memories.

Hooks and `.claude/settings.json` are the mechanical layer under all five. Change a hook only in your own worktree, as a diff in a PR, never to unblock yourself. When a hook or permission blocks you, stop and hand the user the command.

## Conventions

`docs/conventions/` is the single source of truth. The conventions for every area covering a file must be in context before you touch it: Claude Code injects them through `.claude/rules/`; other tools read them from this table.

| Area | Paths | Conventions |
| --- | --- | --- |
| Core | any source file | `docs/conventions/core.md` |
| Testing | test files and test directories | `docs/conventions/testing.md` |

`docs/README.md` (Diátaxis-structured) covers anything outside these areas; shared vocabulary lives in `docs/glossary.md`: a skill that reads or writes a `GLOSSARY.md` uses that file.

## Layout

Topology, components and data flow: `docs/reference/architecture.md`.

## Comments

Comments carry only a non-obvious WHY, in every language. The rule and its example: `docs/conventions/core.md` §Comments.

## Altitude

Build the smallest thing that works; the obligation lives in `docs/conventions/core.md` §Altitude / YAGNI. Before finishing a change that introduced any discretionary construct (new file, helper, wrapper, option, param, interface, generic, or defensive branch), list each one with a keep-or-inline verdict; keep means you can name a second caller or a real WHY. Default to inline/delete. Don't list constructs a convention prescribes, and skip the audit silently when a change added none. Unjustifiable bloat is a `/simplify` candidate.

## Git workflow (CRITICAL)

- NEVER work on or push to the trunk (`GIT_TRUNK` in `.claude/project.env`, default `main`). PRs only.
- ALWAYS use `.claude/bin/claude-hooks worktree-create <name>` (creates `.worktrees/<name>` on `feature/<name>`). NEVER `git checkout -b` in the main worktree.
- `git branch --show-current` MUST NOT be the trunk before committing.
- Remove a worktree only with `.claude/bin/claude-hooks worktree-remove <name>`: it keeps one that still holds unpushed work. Never `git worktree remove` or `git branch -D` yourself.

## Key commands

Lint, typecheck, test and install commands live in `.claude/project.env` (`LINT_CMD`, `TYPECHECK_CMD`, `TEST_CMD`, `INSTALL_CMD`). They are empty here: `verify` picks the checks from the paths a branch changes.

| Area | Commands |
| --- | --- |
| `tools/hooks-rs` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, each from that directory or with `--manifest-path` |
| `tools/review` | `pnpm --dir tools/review typecheck`, `pnpm --dir tools/review test` |

- **Before a push:** commit, then run `.claude/bin/claude-hooks verify`. It runs those checks on the committed tree and stamps it green; the pre-push hook (`claude-hooks pre-push`) refuses a tree without that stamp.
- **Heavy commands** (a whole-repo typecheck or test run outside verify): `.claude/bin/claude-hooks gate-lock <cmd>`, so parallel worktrees take turns instead of starving each other; `GATE_SLOTS` in `.claude/project.env` sets how many run at once (default 1).
- **Formatting and lint:** run the lint command before handing work back. (Claude Code only: don't run it manually; its `Stop` hook formats and lints the files you touched. A worker session's hook does neither, so a worker runs both itself. With the commands empty, run `rustfmt --edition 2021` on the Rust files you changed.)
- **After cloning:** `bash setup.sh` installs the git hooks and the binary. Rerun it when a `source-check` warning says the binary and `tools/hooks-rs` differ.

## Gotchas

- A change under `plugins/<name>/`, its `docs/` aside, must raise that plugin's `version`; a new skill or agent also goes in `.claude-plugin/shipped.txt` (`claude-hooks check-plugins`).
- No added line may hold an em or en dash (`claude-hooks check-dashes`).
- `AGENTS.md`, the conventions, the architecture, the security model and the glossary have a twin under `skeleton/`, which template releases ship in their place: edit the twin to change what an existing copy receives. A newly set-up project gets `tools/hooks-rs/src/init/` instead.
