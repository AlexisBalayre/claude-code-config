# claude-code-config

**A complete Claude Code setup for any repo: path-scoped rules, 12 skills, 14
subagents, 11 deterministic hooks, and a multi-agent PR review that runs in GitHub Actions.**

[![Stars](https://img.shields.io/github/stars/AlexisBalayre/claude-code-config?style=flat-square)](https://github.com/AlexisBalayre/claude-code-config/stargazers)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)

A complete, opinionated **[Claude Code](https://code.claude.com/docs)** configuration: rules,
skills, subagents, and deterministic hooks, wired together and documented end to end. It is
**stack-agnostic**: nothing assumes a language, package manager, or layout. Install the plugins in any
project and run **`/guards:setup-project`**: it creates the files no plugin can carry and fills them
with that project's commands, conventions and architecture docs.

![The bundled statusline: working directory, git branch, model, effort level, session name, a context-usage bar, 5-hour and 7-day rate limits, token counts, and live session cost](assets/statusline.png)

<sub>The status line, which the setup offers, <a href="tools/hooks-rs/src/statusline.rs"><code>claude-hooks statusline</code></a>: directory, branch (red on <code>main</code>), model, effort, session name, a context-usage bar, 5h/7d rate limits with reset countdowns, token counts, and live session cost.</sub>

> **TL;DR**: install the plugins in your repo, run `/guards:setup-project`,
> and you have path-scoped conventions, a quality gate on every turn, a multi-agent PR review, and a worktree-first
> workflow that never lets an agent commit to `main`.

---

## Quickstart

1. **Install the plugins** from your repo's root, at project scope:
   ```bash
   claude plugin marketplace add mattpocock/skills#v1.3.2
   claude plugin install mattpocock-skills@mattpocock --scope project
   claude plugin install core --marketplace AlexisBalayre/claude-code-config --scope project
   claude plugin install review --marketplace AlexisBalayre/claude-code-config --scope project
   claude plugin install guards --marketplace AlexisBalayre/claude-code-config --scope project
   claude plugin install engineering --marketplace AlexisBalayre/claude-code-config --scope project
   ```
   A `mattpocock` marketplace you already have keeps its own ref, and the install takes that one.
   Check after the add that `claude plugin marketplace list --json` shows it at `v1.3.2`. If not, run
   `claude plugin marketplace remove mattpocock`, undo what that changed in `.claude/settings.json`,
   and add it again.
   - `mattpocock-skills`: [Matt Pocock's plugin](https://github.com/mattpocock/skills), his skills such as `tdd`, `diagnosing-bugs` and `grilling`, pinned to a tag. A new version arrives only when you move the tag. If you installed `pocock@claude-code-config`, uninstall it: the marketplace no longer lists it.
   - `core`: the PR and issue skills and the proactive review agents.
   - `review`: the `pr-ci-review` skill, seven reviewers, an adjudicator and a validator, run by your own CI workflow and sandbox setup (the plugin carries neither), and `bugs-hunt` and `review-retro`, run by hand.
   - `guards`: the session hooks and `setup-project`. Project scope only. The hooks run `.claude/bin/claude-hooks` in the project and refuse blocked calls until that binary is there, so set the project up next. See [`plugins/guards/README.md`](plugins/guards/README.md) and [Adopt the plugins](docs/how-to/adopt-the-plugins.md).
   - `engineering`: `house-writing-rules`, on top of Matt Pocock's `writing-for-agents`, and `obsidian-vault`.

   `lead-board@claude-code-config`, the board of a [lead session](docs/how-to/run-a-lead-and-workers.md), is optional.

   **Updates and pinning.** The installs and the setup record both marketplaces and the set in
   `.claude/settings.json`. Add `"autoUpdate": true` there if you want this template's plugins to update by themselves:
   ```json
   {
     "extraKnownMarketplaces": {
       "claude-code-config": {
         "source": { "source": "github", "repo": "AlexisBalayre/claude-code-config" },
         "autoUpdate": true
       },
       "mattpocock": {
         "source": { "source": "github", "repo": "mattpocock/skills", "ref": "v1.3.2" }
       }
     },
     "enabledPlugins": {
       "core@claude-code-config": true,
       "review@claude-code-config": true,
       "guards@claude-code-config": true,
       "engineering@claude-code-config": true,
       "mattpocock-skills@mattpocock": true
     }
   }
   ```
   Auto-update is off by default for third-party marketplaces and runs in interactive sessions
   only. A merge to `main` is a release, so with it on you run new plugin code from `main`. To review
   a release first, leave auto-update off, or pin the marketplace to a plugin tag, such as
   `guards--v1.6.0` (`claude plugin marketplace add AlexisBalayre/claude-code-config#<tag>`). The tag
   fixes every plugin of the marketplace at that commit
   ([which tag to pin](docs/how-to/adopt-the-plugins.md#pin-the-marketplace-to-a-plugin-tag)); the
   `vX.Y.Z` and `template-vX.Y.Z` tags are not plugin releases. A headless `claude -p` run updates
   explicitly, one plugin per call: `claude plugin update core@claude-code-config`.
2. **Set the project up.** Start Claude Code at the root of your repo's main checkout and run
   `/guards:setup-project`. It first prints a `sh .../claude-hooks-setup` command: run it in your own
   terminal. It fetches the `claude-hooks` binary the hooks run, for Linux on x86_64 or aarch64, or
   macOS on Apple silicon or Intel, and installs the git hooks. Run the skill again: it surveys the
   codebase, confirms what it found with you, creates and fills `.claude/project.env`, `AGENTS.md` and
   `docs/conventions/` with one rule loader per area, and writes the protective rules to
   `.claude/settings.json`, which you accept in Claude Code's permission prompt. It also prints the
   `lead` and `workers` shell functions, for you to paste, and the `claudeMdExcludes` line, which the
   skill writes to `.claude/settings.local.json` if you ask it for that file.
3. **Commit.** Run the setup command again, since the git hooks pin commands the skill filled in,
   then commit and open a PR. Run `/guards:setup-project` again whenever the project grows a new area:
   it keeps what you wrote.

Until `.claude/project.env` names a command, every hook no-ops, so nothing breaks before the
project is set up.

---

## Why this one

Most published Claude Code configs are a personal `CLAUDE.md` plus a pile of commands, shaped
around one stack. This one is built on three different bets:

- **Nothing assumes your stack.** Commands, conventions, naming rules and the trunk name live in
  one `project.env` profile that `/guards:setup-project` fills in by surveying your codebase. You are
  not deleting someone else's Python hooks from a TypeScript repo.
- **The important rules are deterministic, not prompted.** The hooks (0 tokens, no model in
  the loop) enforce formatting, the convention spot-check, file naming, generated-file protection
  and the never-commit-to-`main` rule. An agent cannot talk its way past a hook.
- **The PR review is a pipeline, not a prompt.** A deterministic preflight resolves the head and
  the full-vs-incremental mode, seven gated reviewers report, an adjudicator gives a second opinion when the
  findings call for one, a validator refutes weak findings, and a poster script writes the result. The model has no write channel to your PR, which is both the
  injection defense and the reason a dead run still posts "not reviewed".

## What's inside

| Layer | Count | What it does |
| :---- | :---- | :----------- |
| **`AGENTS.md`** + **`CLAUDE.md`** | 2 | Always-on project memory, layered: `AGENTS.md` is the tool-agnostic base (role, conventions map, comments/altitude discipline, git workflow) any coding agent can read; `CLAUDE.md` just imports it and adds Claude Code-only notes. Kept tiny on purpose. |
| **`project.env`** | 1 | The project profile: format/lint/typecheck/test/install commands, generated paths, file-naming pattern, trunk. Every hook and script reads it; an empty key turns its check off. |
| **`rules/`** | 2+ | Path-scoped symlinks (core, testing, plus one per project area once set up) that load `docs/conventions/*.md` only when you touch files matching the doc's `paths:`. |
| **`plugins/core/`** | 8 | The [`core` plugin](plugins/core/README.md): `pr-description`, `file-ticket`, `resolve-merge-conflicts` and `address-review-comments`, plus four proactive agents (`core:convention-checker`, `core:migration-reviewer`, `core:security-reviewer`, `core:architecture-explainer`). |
| **`plugins/review/`** | 12 | The [`review` plugin](plugins/review/README.md): `pr-ci-review` with its 9 `review-*` agents (7 reviewers, an adjudicator and a validator), `bugs-hunt` and `review-retro`. |
| **`plugins/guards/`** | 4 | The [`guards` plugin](plugins/guards/README.md): the hooks below, the `comment-pruner` agent one of them dispatches, and the `setup-project`, `lead` and `ci-and-agent-config` skills. |
| **`plugins/engineering/`** | 2 | The [`engineering` plugin](plugins/engineering/README.md): `house-writing-rules`, read on top of Matt Pocock's `writing-for-agents`, and `obsidian-vault`. General engineering skills (TDD, debugging, grilling, domain modeling, prototyping) come from [his plugin](https://github.com/mattpocock/skills), installed in step 1 of the [Quickstart](#quickstart). |
| **hooks** | 11 | Zero-LLM subcommands of the `claude-hooks` binary on lifecycle events: quality gate, convention spot-check, comment-pruner dispatch, git safety, push gate, frozen paths, generated-file protection, file-naming validation, tool-result size warning, post-compaction state, binary source check. All stack-specific values come from `project.env`. |

The full architecture — what loads when, the context budget, and how to extend each layer — is
documented in **[`docs/explanation/claude-directory.md`](docs/explanation/claude-directory.md)**. For what each skill and agent does,
see the README of its plugin under **[`plugins/`](plugins/)**.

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
preflight (PR-head checkout, full-vs-incremental mode), the `/review:pr-ci-review` orchestrator (which
spawns the `review-*` agents and emits a structured record), and a poster script that renders
the record to the PR (inline comments for blocking findings, one summary comment edited each
round with the rest in collapsed sections), and a commit status so an unreviewed diff is never mistaken for a clean one. The model itself
has **no write channel** to the PR: managed settings that no file in the PR can widen limit it
to read-only tools and a sandboxed shell, which is both the prompt-injection defense and the
delivery guarantee (a dead run still posts "not reviewed").
The deterministic half lives in **[`tools/review/`](tools/review/)** (preflight, schema,
poster, metrics — with the design and threat model in its README); each run's record is
appended to a `ci/review-metrics` orphan branch that the `/review:review-retro` skill mines to
improve the pipeline itself, by hand or weekly from
[`review-retro.yml`](.github/workflows/review-retro.yml), which only opens a PR.

Your repository calls the workflow from its own: see
[Use the CI review from another repository](docs/how-to/use-the-ci-review.md).

**Turning it on** takes the workflow call in that guide, then three steps in your own repo:

```bash
# 1. Install the Claude GitHub App at https://github.com/apps/claude
# 2. Mint a token and store it as a repo secret
claude setup-token && gh secret set CLAUDE_CODE_OAUTH_TOKEN
# 3. Create the metrics sink once
git push origin "$(git commit-tree "$(git hash-object -t tree /dev/null)" -m 'review-metrics: init')":refs/heads/ci/review-metrics
```

**Tickets in another tracker.** The review reads the GitHub issues a PR closes or links. For a
tracker such as `T-123`, commit a bash script that prints the PR's ticket, name it in
`REVIEW_TICKET_SCRIPT` (`.claude/project.env`), and store a read-only token of that tracker:
`gh secret set REVIEW_TICKET_TOKEN`. The script and the key are read from the default branch, and
the script runs only for a PR that the owner, a member or a collaborator opened. The
script gets the PR number as `$1`, an empty directory and only `PATH`, `HOME` and
`REVIEW_TICKET_TOKEN`, so it names the repository itself and has no GitHub token. Its first
64,000 bytes are the round's ticket; a script that fails, or prints nothing, leaves the review
without one. The review quotes ticket lines on the PR, and the run's artifacts hold the ticket
for a day: on a public repository that publishes a private tracker's text.

The review bills whoever's token `CLAUDE_CODE_OAUTH_TOKEN` holds, so the job runs **only when the actor is the
repository owner**: the person who opened or pushed to the PR, or who commented `@claude review`.
A PR from anyone else is skipped, spending nothing, and so is a re-run anyone else starts. One
exception: a PR opened or marked ready by the bot that `REVIEW_APP_BOT` names
([the App the agents post as](docs/how-to/use-the-ci-review.md#a-github-app-the-agents-post-as)). The
repository variable `REVIEW_ALLOW_WRITE_ACTORS`, set to `true`, also lets anyone with write
access trigger and bill it; an organization repo needs it, because its owner is the organization,
which matches no user ([who can trigger it](docs/how-to/use-the-ci-review.md#who-can-trigger-it)).

**Asking by comment.** `@claude review` on a PR runs the review on demand, and the words right
after it on the same line, in any order, shape it. The first word that is not one of them ends
the request, so `@claude review, thanks` is a plain review.

| Comment | Review |
| :------ | :----- |
| `@claude review` | the changes since the last complete review; the whole PR when there is none, when it reviewed this same head, or after a rebase or a merge of anything but the base |
| `@claude review full` | the whole PR diff |
| `@claude review quick` | correctness, plus security when a trust boundary is touched, one instance each |
| `@claude review deep` | every area the change touches; two `correctness` and two `security` instances; `simplicity` on Opus; the orchestrator at high effort |
| `@claude review security qa` | only the named areas (`correctness`, `security`, `qa`, `perf`, `quality`, `simplicity`) |

**Models and limits.** The orchestrator runs on Sonnet and asks an Opus subagent once, before
consolidating, when a reviewer reports an important finding or two disagree. It picks each reviewer's
model and effort from the diff. Unless the diff is docs-only or tests-only, `security` and
`correctness` run on Opus at high effort, `correctness` at medium on a small change. Each area gets one instance;
`correctness` and `security` get a second past about 800 changed lines or 15 files. A docs-only or
tests-only diff gets one instance per area, and a tests-only one no `security`, unless the comment
asks for a depth or areas. The validator runs on Sonnet at medium effort, raised for risky code.

A quick or area-restricted review is partial: the next review diffs from the last complete one,
so what it skipped is covered then; comment `@claude review` for a complete pass now. A partial
pass gives no verdict on `claude-review`: at most it leaves a pending status. The Claude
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
hook blocks `checkout -b`/pushes on `main`, `.claude/bin/claude-hooks worktree-create <name>` spins
up an isolated checkout under `.worktrees/`, the quality hook gates every response, and subagents can
run in their own worktree. Read the full loop in **[`docs/workflow.md`](docs/workflow.md)**.

## Fine-tuning per project

Everything project-specific lives in a few well-known places, so tuning is editing, not rewiring:

| To change... | Edit |
| :----------- | :--- |
| Commands the quality gate, pre-commit, verify, worktree-create and the `Quality` workflow run | `.claude/project.env` |
| Coding rules for an area | `docs/conventions/<area>.md` (loaded by `.claude/rules/<area>-conventions.md`) |
| Cheap structural checks on every turn | `.claude/spot-checks.tsv` |
| What every agent knows up front | `AGENTS.md` (Claude-only notes in `CLAUDE.md`) |
| System shape, security model, vocabulary, decisions | `docs/reference/`, `docs/explanation/`, `docs/glossary.md`, `docs/adr/` |
| Which skills and agents exist | turn a plugin on or off under `/plugin`; for a local one, delete the directory or file, then update its catalog README |

## Repository structure

```
.
├── AGENTS.md                  # tool-agnostic always-on memory (any coding agent)
├── CLAUDE.md                  # thin Claude Code layer: @AGENTS.md + Claude-only notes
├── .env.example               # personal skill values (the tracker's ticket prefix)
├── .github/
│   ├── CODEOWNERS             # default reviewer for every path
│   └── workflows/
│       ├── claude-code-review.yml # the CI review pipeline (preflight → model → poster)
│       ├── claude-review-dislikes.yml # weekly: records the 👎 on closed PRs' findings, no model
│       └── quality.yml        # project.env's lint, typecheck and tests, plus the dash and agent-config checks
├── .claude-plugin/            # marketplace.json and shipped.txt: the published plugins and their contents
├── plugins/                   # the core, review, guards, engineering and lead-board plugins
├── tools/review/              # deterministic review tooling (schema, poster, metrics)
├── setup.sh                   # fetches .claude/bin/claude-hooks and installs the pre-commit and pre-push git hooks that run it (once per clone, again after a pull that changes tools/hooks-rs or .claude/template.lock; `--shortcuts` also installs the lead and workers shell functions, `--plugins` the enabled plugins)
├── scripts/
│   └── upstream-sync.sh       # merges the template's main into a private fork or mirror, as a draft PR
├── .claude/                   # only what a plugin cannot carry
│   ├── settings.json          # permissions, sandbox, status line and the plugins to enable
│   ├── project.env            # project profile read by hooks and scripts
│   └── rules/                 # path-scoped links to docs/conventions/
└── docs/
    ├── README.md              # Diátaxis index
    ├── glossary.md            # shared vocabulary
    ├── workflow.md            # the worktree-first loop
    ├── conventions/           # source of truth linked from rules/ (core, testing, + areas)
    ├── reference/             # architecture.md
    ├── explanation/           # claude-directory.md (the architecture), security-model.md, ...
    └── adr/                   # decision records
```

## Make it yours

- **New area or stack change?** Re-run `/guards:setup-project` with a focus, e.g.
  `/guards:setup-project the new mobile app`.
- **Don't want a rule/skill/agent?** Delete the file. Each piece is independent.
- **Add your own?** [`docs/explanation/claude-directory.md`](docs/explanation/claude-directory.md)
  has an "Adding new extensions" recipe for every layer, and the `house-writing-rules` skill covers writing new skills.

## Acknowledgments & sources

This config stands on ideas and patterns from:

- **[mattpocock/skills](https://github.com/mattpocock/skills)**: Matt Pocock's library of Claude Code skills and the progressive-disclosure approach to skill design. This template vendors no copy: it installs his plugin, pinned to a tag.
- **[shanraisshan/claude-code-best-practice](https://github.com/shanraisshan/claude-code-best-practice)** — a practical catalog of Claude Code best practices.
- **[Claude Code documentation](https://code.claude.com/docs)** — the official reference for settings, hooks, skills, subagents, and slash commands.

## License

[MIT](LICENSE). If it saves you an afternoon of wiring, a star helps other people find it.
