# claude-code-config

**A complete Claude Code setup you can drop into any repo: path-scoped rules, 7 skills, 12
subagents, 7 deterministic hooks, and a multi-agent PR review that runs in GitHub Actions.**

[![Use this template](https://img.shields.io/badge/use%20this-template-2ea44f?style=flat-square&logo=github)](https://github.com/AlexisBalayre/claude-code-config/generate)
[![Stars](https://img.shields.io/github/stars/AlexisBalayre/claude-code-config?style=flat-square)](https://github.com/AlexisBalayre/claude-code-config/stargazers)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)

A complete, opinionated **[Claude Code](https://code.claude.com/docs)** configuration template: rules,
skills, subagents, and deterministic hooks, wired together and documented end to end. It is
**stack-agnostic**: nothing assumes a language, package manager, or layout. Copy it into any
project, run **`/adapt-to-project`**, and the template fills in that project's commands,
conventions, architecture docs, and prunes what the project can't use.

![The bundled statusline: working directory, git branch, model, effort level, session name, a context-usage bar, 5-hour and 7-day rate limits, token counts, and live session cost](assets/statusline.png)

<sub>The bundled <a href=".claude/statusline.sh"><code>statusline.sh</code></a>: directory, branch (red on <code>main</code>), model, effort, session name, a context-usage bar, 5h/7d rate limits with reset countdowns, token counts, and live session cost.</sub>

> **TL;DR** — Copy the template into your repo, run `/adapt-to-project`, and you have path-scoped
> conventions, a quality gate on every turn, a multi-agent PR review, and a worktree-first
> workflow that never lets an agent commit to `main`.

---

## Why this one

Most published Claude Code configs are a personal `CLAUDE.md` plus a pile of commands, shaped
around one stack. This one is built on three different bets:

- **Nothing assumes your stack.** Commands, conventions, naming rules and the trunk name live in
  one `project.env` profile that `/adapt-to-project` fills in by surveying your codebase. You are
  not deleting someone else's Python hooks from a TypeScript repo.
- **The important rules are deterministic, not prompted.** 7 shell hooks (0 tokens, no model in
  the loop) enforce formatting, the convention spot-check, file naming, generated-file protection
  and the never-commit-to-`main` rule. An agent cannot talk its way past a hook.
- **The PR review is a pipeline, not a prompt.** A deterministic preflight resolves the head and
  the full-vs-incremental mode, seven gated reviewers report, a validator refutes weak findings, and
  a poster script writes the result. The model has no write channel to your PR, which is both the
  injection defense and the reason a dead run still posts "not reviewed".

## What's inside

| Layer | Count | What it does |
| :---- | :---- | :----------- |
| **`AGENTS.md`** + **`CLAUDE.md`** | 2 | Always-on project memory, layered: `AGENTS.md` is the tool-agnostic base (role, conventions map, comments/altitude discipline, git workflow) any coding agent can read; `CLAUDE.md` just imports it and adds Claude Code-only notes. Kept tiny on purpose. |
| **`project.env`** | 1 | The project profile: format/lint/typecheck/test/install commands, generated paths, file-naming pattern, trunk. Every hook and script reads it; an empty key turns its check off. |
| **`rules/`** | 2+ | Path-scoped symlinks (core, testing, plus one per project area once adapted) that load `docs/conventions/*.md` only when you touch files matching the doc's `paths:`. |
| **`skills/`** | 7 | The workflows bound to this template's own machinery: setup (`adapt-to-project`), PR & review (`pr-description`, `pr-ci-review`, `address-review-comments`, `review-retro`) and agent config (`writing-for-agents`, `ci-and-agent-config`). General engineering skills (planning, TDD, debugging, grilling, domain modeling) come from the [mattpocock/skills](https://github.com/mattpocock/skills) plugin: `claude plugin install mattpocock-skills@claude-plugins-official`. |
| **`agents/`** | 13 | Isolated subagents: 4 proactive (`convention-checker`, `migration-reviewer`, `security-reviewer`, `architecture-explainer`), 8 `review-*` agents (7 reviewers + validator) dispatched by `pr-ci-review`, and `comment-pruner` dispatched by its Stop hook. |
| **`hooks/`** | 10 | Zero-LLM shell scripts on lifecycle events: quality gate, convention spot-check, comment-pruner dispatch, git safety, push gate, frozen paths, generated-file protection, file-naming validation, tool-result size warning, post-compaction state. All stack-specific values come from `project.env`. |

The full architecture — what loads when, the context budget, and how to extend each layer — is
documented in **[`.claude/README.md`](.claude/README.md)**. For when and how to use each skill,
see the **[skill catalog](.claude/skills/README.md)**.

```
┌──────────────────────────────────────────────┐
│  Always-On     AGENTS.md (via CLAUDE.md)       │
│                · skill descriptions            │
│  On-Demand     path-scoped rules · skill bodies│
│  Isolated      subagents (own context window)  │
│  External      hooks (deterministic, 0 tokens) │
└──────────────────────────────────────────────┘
```

## The CI review pipeline

The multi-agent PR review runs end to end in GitHub Actions:
**[`claude-code-review.yml`](.github/workflows/claude-code-review.yml)** wires a deterministic
preflight (PR-head checkout, full-vs-incremental mode), the `/pr-ci-review` orchestrator (which
spawns the `review-*` agents and emits a structured record), and a poster script that renders
the record to the PR — inline comments for blocking findings, collapsed sections for the rest,
and a commit status so an unreviewed diff is never mistaken for a clean one. The model itself
has **no write channel** to the PR: managed settings that no file in the PR can widen limit it
to read-only tools and a sandboxed shell, which is both the prompt-injection defense and the
delivery guarantee (a dead run still posts "not reviewed").
The deterministic half lives in **[`tools/review/`](tools/review/)** (preflight, schema,
poster, metrics — with the design and threat model in its README); each run's record is
appended to a `ci/review-metrics` orphan branch that the `/review-retro` skill mines to
improve the pipeline itself.

**Turning it on** takes three steps, all in your own repo:

```bash
# 1. Install the Claude GitHub App (the action trades an OIDC token for its own)
#    at https://github.com/apps/claude
# 2. Mint a token and store it as a repo secret
claude setup-token && gh secret set CLAUDE_CODE_OAUTH_TOKEN
# 3. Create the metrics sink once
git push origin "$(git commit-tree "$(git hash-object -t tree /dev/null)" -m 'review-metrics: init')":refs/heads/ci/review-metrics
```

The review bills whoever's token that secret holds, so the job runs **only when the actor is the
repository owner**: the person who opened or pushed to the PR, or who commented `@claude review`.
A PR from anyone else is skipped, spending nothing, and so is a re-run anyone else starts. Widen
or narrow that gate in the job's `if:`; on an organization repo `github.repository_owner` is the
org name, which matches no user, so replace both of its uses with the logins (or a team check)
you want to allow.

**Asking by comment.** `@claude review` on a PR runs the review on demand, and the words right
after it on the same line, in any order, shape it. The first word that is not one of them ends
the request, so `@claude review, thanks` is a plain review.

| Comment | Review |
| :------ | :----- |
| `@claude review` | the changes since the last complete review; the whole PR when there is none, when it reviewed this same head, or after a rebase or a merge from the base |
| `@claude review full` | the whole PR diff |
| `@claude review quick` | correctness, plus security when a trust boundary is touched, one instance each |
| `@claude review deep` | every area, gate or not (`spec` still needs an issue the PR closes); one more instance of each size-scaled area (up to 3); maintainability on Opus; the orchestrator at high effort |
| `@claude review security docs` | only the named areas (`correctness`, `security`, `context`, `conventions`, `maintainability`, `docs`), plus `spec` when the PR closes an issue |

A quick or area-restricted review is partial: the next review diffs from the last complete one,
so what it skipped is covered then; comment `@claude review` for a complete pass now. A partial
pass never sets the `claude-review` status, whatever its outcome. The Claude
GitHub App reacts 👀 to any `@claude` mention on its own, and the review adds its verdict as a
reaction when it ends: 🚀 (no important findings), 👍 (no important findings from a partial review),
👎 (important findings posted), or 😕
(not reviewed: the run failed or was cancelled, or the PR had closed). A request that waits behind
a running review can be displaced by a later push to the PR; it then never starts, and its comment
keeps the App's 👀 with no verdict after it, so comment again.

One upstream rule to expect: the App only mints a token when the workflow file on the PR branch
is byte-identical to the copy on the default branch, so **a PR that edits
`claude-code-review.yml` cannot be reviewed until it merges** (the run 401s, and the poster
marks the diff "not reviewed"). That is the guard against a PR rewriting the very workflow that
reviews it; land workflow changes first, then review the rest normally.

## The worktree-first workflow

The spine of this setup: **never work on `main`, one git worktree per task.** The `git-safety`
hook blocks `checkout -b`/pushes on `main`, `scripts/worktree-create.sh <name>` spins up an isolated
checkout under `.worktrees/`, the quality hook gates every response, and subagents can run in
their own worktree. Read the full loop in **[`docs/workflow.md`](docs/workflow.md)**.

## Quickstart

1. **Copy the template into your repo.**
   ```bash
   git clone https://github.com/AlexisBalayre/claude-code-config.git
   cd claude-code-config
   cp -R .claude AGENTS.md CLAUDE.md docs scripts tests ../your-repo/
   # optional: the CI review pipeline
   cp -R .github tools ../your-repo/
   chmod +x ../your-repo/.claude/hooks/*.sh ../your-repo/.claude/statusline.sh ../your-repo/scripts/*
   ```
   Merge `.gitignore` entries by hand. If the repo already has a `CLAUDE.md` or `AGENTS.md`, keep
   it aside: the next step merges its content. Then fetch the `claude-hooks` binary the hooks run,
   for macOS on Apple silicon or Linux on x86_64 or aarch64:
   ```bash
   cd ../your-repo
   curl -fsSL --create-dirs -o .claude/bin/claude-hooks "https://github.com/AlexisBalayre/claude-code-config/releases/latest/download/claude-hooks-$(uname -s | tr '[:upper:]' '[:lower:]')-$(uname -m)"
   chmod +x .claude/bin/claude-hooks
   ```
   On another platform, build it with Rust: `cargo build --release` in `tools/hooks-rs`, then copy
   `target/release/claude-hooks` to `.claude/bin/`.
2. **Adapt it.** In a worktree of your repo (`scripts/worktree-create.sh adapt-claude-config`), run
   `/adapt-to-project`. It surveys the codebase, confirms the detected stack with you, then fills
   every `TODO(adapt)` slot: `.claude/project.env`, `AGENTS.md`, `docs/conventions/` plus one rule
   loader per area, the architecture/security/glossary docs, and `CODEOWNERS`. It ends by pruning
   the skills and agents the project can't use (no database, no GitHub PR review...).
   Re-run it whenever the project grows a new area.
3. **Opt into your tools.** Copy `.claude/settings.local.json.example` to
   `.claude/settings.local.json` (gitignored) and add your personal permissions / MCP servers.
4. **Personalize.** Copy `.env.example` to `.env` (gitignored) and fill in your
   tracker's ticket prefix.

Until `.claude/project.env` names a command, every hook no-ops, so nothing breaks before the
project is adapted.

## Fine-tuning per project

Everything project-specific lives in a few well-known places, so tuning is editing, not rewiring:

| To change... | Edit |
| :----------- | :--- |
| Commands the quality gate, pre-commit, verify and worktree scripts run | `.claude/project.env` |
| Coding rules for an area | `docs/conventions/<area>.md` (loaded by `.claude/rules/<area>-conventions.md`) |
| Cheap structural checks on every turn | `.claude/spot-checks.tsv` |
| What every agent knows up front | `AGENTS.md` (Claude-only notes in `CLAUDE.md`) |
| System shape, security model, vocabulary, decisions | `docs/reference/`, `docs/explanation/`, `docs/glossary.md`, `docs/adr/` |
| Which skills and agents exist | delete the directory or file, then update its catalog README |

## Repository structure

```
.
├── AGENTS.md                  # tool-agnostic always-on memory (any coding agent)
├── CLAUDE.md                  # thin Claude Code layer: @AGENTS.md + Claude-only notes
├── .env.example               # personal skill values (the tracker's ticket prefix)
├── .github/
│   ├── CODEOWNERS             # default reviewer for every path
│   └── workflows/
│       └── claude-code-review.yml # the CI review pipeline (preflight → model → poster)
├── tools/review/              # deterministic review tooling (schema, poster, metrics)
├── scripts/
│   ├── worktree-create.sh     # scripts/worktree-create.sh <name>
│   ├── worktree-remove.sh     # scripts/worktree-remove.sh <name>... | --merged (worktree, then branch once safe)
│   ├── setup.sh               # installs the git hooks below (run once per clone)
│   ├── pre-commit             # lints the staged files, blocks local-only paths
│   ├── verify.sh              # lint, typecheck and tests on the committed tree; stamps it green
│   ├── pre-push               # refuses a push without a green stamp or above the PR size cap
│   └── gate-lock.sh           # one heavy command at a time across worktrees
├── tests/
│   ├── scripts/               # shell harnesses for scripts/ (bash tests/scripts/<name>.test.sh)
│   └── hooks/                 # shell harnesses for .claude/hooks/
├── .claude/
│   ├── README.md              # architecture deep-dive (start here)
│   ├── settings.json          # permissions + hook wiring
│   ├── project.env            # project profile read by hooks and scripts
│   ├── spot-checks.tsv        # convention spot-checks
│   ├── settings.local.json.example
│   ├── statusline.sh
│   ├── rules/  skills/  agents/  hooks/
└── docs/
    ├── README.md              # Diátaxis index
    ├── glossary.md            # shared vocabulary
    ├── workflow.md            # the worktree-first loop
    ├── conventions/           # source of truth linked from rules/ (core, testing, + areas)
    ├── reference/             # architecture.md
    ├── explanation/           # security-model.md, claude-code-practices.md
    └── adr/                   # decision records (none shipped)
```

## Make it yours

- **New area or stack change?** Re-run `/adapt-to-project` with a focus, e.g.
  `/adapt-to-project the new mobile app`.
- **Don't want a rule/skill/agent?** Delete the file. Each piece is independent.
- **Add your own?** [`.claude/README.md`](.claude/README.md) has an "Adding new extensions"
  recipe for every layer, and the `writing-for-agents` skill covers writing new skills.

## Acknowledgments & sources

This config stands on ideas and patterns from:

- **[mattpocock/skills](https://github.com/mattpocock/skills)**: Matt Pocock's library of Claude Code skills and the progressive-disclosure approach to skill design. This template no longer vendors copies: install the plugin for the engineering skills.
- **[shanraisshan/claude-code-best-practice](https://github.com/shanraisshan/claude-code-best-practice)** — a practical catalog of Claude Code best practices.
- **[Claude Code documentation](https://code.claude.com/docs)** — the official reference for settings, hooks, skills, subagents, and slash commands.

## License

[MIT](LICENSE). If it saves you an afternoon of wiring, a star helps other people find it.
