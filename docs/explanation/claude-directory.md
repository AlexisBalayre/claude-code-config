# The `.claude/` directory and the plugins

`.claude/` holds the project's settings, profile and rules, which a plugin cannot carry; the skills, agents and hooks come from the [plugins](#6-plugins) ([ADR 0005](../adr/0005-claude-holds-what-a-plugin-cannot-carry.md)). Run `/guards:setup-project` after installing them; it creates these files and fills them from the code. All of it extends Claude's agentic loop: the cycle of reasoning, tool use, and iteration that powers every session.

## How It All Fits Together

```
┌─────────────────────────────────────────────────────────┐
│                    Always-On Context                     │
│  AGENTS.md via CLAUDE.md (project rules, commands)       │
│  Rules without paths (unconditional)                     │
│  Skill descriptions (names + one-liners)                 │
│  MCP tool schemas                                        │
├─────────────────────────────────────────────────────────┤
│                    On-Demand Context                      │
│  Rules with paths (load when matching files opened)      │
│  Skill full content (load when invoked/relevant)         │
│  Subdirectory CLAUDE.md files                            │
├─────────────────────────────────────────────────────────┤
│                    Isolated Context                       │
│  Subagents (own context window, return summary)          │
├─────────────────────────────────────────────────────────┤
│                    External (Zero Cost)                   │
│  Hooks (claude-hooks binary, no LLM, deterministic)      │
└─────────────────────────────────────────────────────────┘
```

**Context budget matters.** Everything in "Always-On" consumes tokens every turn. Rules with `paths:` and skills with descriptions load on-demand, saving context. Subagents run in isolated windows. Hooks cost zero context.

What a session pays for this config, in approximate tokens (bytes / 4), so additions stay deliberate:

| Surface | Loaded | Cost |
|---|---|---|
| `CLAUDE.md` + `AGENTS.md` | every session | ~1.0k |
| Descriptions of the model-invocable skills | every session | ~0.7k |
| Descriptions of all 13 agents | every session | ~0.8k |
| `docs/conventions/core.md` | first source file touched | ~0.8k as shipped, grows when adapted |
| `testing.md` / each area doc | first file touched in that area | ~0.4k as shipped; aim for ≤3k each |

A rule fires on the first Read, Edit, or Write of a matching path (not on MCP results) and injects the whole doc it links to, so each convention doc is paid once per session per area. Keep them obligations-only, never instruct the model to Read one, and prefer `disable-model-invocation: true` for user-only skills since agents have no equivalent switch.

---

## Directory Structure

```
.claude/
├── settings.json              # Shared project config (permissions, plugins)
├── project.env                # Project profile: commands, generated paths, naming, trunk
│
├── rules/                 # Symlinks to docs/conventions/ (auto-load by path)
│   ├── core-conventions.md
│   └── testing-conventions.md     # + one <area>-conventions.md per area, added when adapting
│
└── bin/claude-hooks       # Deterministic hooks, one subcommand each (gitignored; setup.sh)
    ├── quality-checks             # Stop: format/lint the dirty files of the session's tree
    ├── convention-spot-check      # Stop: spot-checks.tsv scan (blocks once)
    ├── comment-pruner             # Stop: dispatch the comment-pruner subagent on new comments
    ├── git-safety                 # PreToolUse(Bash): block dangerous git/shell ops
    ├── push-gate                  # PreToolUse(Bash): ask before a first push or a merge
    ├── frozen-paths               # PreToolUse(Edit|Write|NotebookEdit): block frozen paths
    ├── tool-result-size           # PostToolUse: warn on a context-crowding result
    ├── protect-generated          # PreToolUse(Edit|Write): block generated files
    ├── validate-file-naming       # PreToolUse(Write): enforce the project's file naming
    ├── post-compact-state         # SessionStart(compact): re-inject live git/PR state
    ├── source-check               # SessionStart: warn on a binary built from other sources
    └── pin-check                  # SessionStart: warn on a binary other than the plugin's pin
```

The doc of each subcommand is in `plugins/guards/docs/`, the worker templates in `plugins/guards/worker/` (a project's own copy goes in `.claude/worker/`) and the lead's board mod in `plugins/lead-board/`.

This repository tracks five files there, each for a reason:

| File | Why no plugin can carry it |
| :--- | :------------------------- |
| `settings.json` | a plugin sets no permissions, sandbox, `env` or `statusLine`, and cannot enable itself |
| `project.env` | it holds this project's commands, paths and trunk, which the binary reads from the checkout |
| `rules/README.md` | the catalog of this project's own rules, which a plugin's files cannot list |
| `rules/core-conventions.md` | Claude Code loads a path-scoped rule from a project or a user, never from a plugin |
| `rules/testing-conventions.md` | the same, for the testing doc |

A project may add its own: skills, agents, `worker/` templates, `spot-checks.tsv`, and a `review-manifest.md` of rules every CI reviewer applies, which the review reads from the default branch and `/guards:setup-project` writes. `bin/`, `settings.local.json` and `template.lock` are written by a tool or by you, and no plugin ships them.

---

## Extension Points Explained

### 1. `AGENTS.md` + `CLAUDE.md`: Project Memory

The root `AGENTS.md` contains the universal rules every AI coding agent sees: role, conventions map, comment/altitude discipline, git workflow, key commands. It is tool-agnostic: Cursor, Claude Code and anything else read the same base. `CLAUDE.md` is a thin Claude Code layer: it imports `AGENTS.md` (`@AGENTS.md`) and adds only Claude-specific notes (e.g. that path-scoped rules auto-load). Both kept tiny to minimize context cost.

**When to edit:** Add universal rules to `AGENTS.md`; Claude-only lines go in `CLAUDE.md`. For area-specific rules, use `rules/` instead.

### 2. `rules/`: path-scoped convention loaders

Each rule is a symlink to a convention doc, and the doc's own `paths:` frontmatter says which files load it:

```
.claude/rules/api-conventions.md -> ../../docs/conventions/api.md

---
paths:
  - "src/api/**"
---
# API conventions
```

A rule that `@import`s a doc loads it at session start whatever its `paths:` say; a symlink loads it only when a matching file is touched.

**Key insight:** the rule is a trigger; `docs/conventions/` is the single source of truth (readable by humans and non-Claude tools too). This keeps always-on context small while ensuring full detail loads exactly when a matching file is touched.

**When to add a rule:** When conventions are specific to a file path pattern and should auto-load when editing those files.

**Catalog:** [`rules/README.md`](../../.claude/rules/README.md) lists every rule, its path scope, and what it enforces.

### 3. `skills/`: Auto-Discoverable Workflows

Skills are directories with a `SKILL.md` that Claude discovers automatically. Claude sees the description at session start (tiny context cost) and loads the full content when the skill is relevant.

This template's skills ship in its [plugins](#6-plugins), and general engineering skills come from [Matt Pocock's plugin](https://github.com/mattpocock/skills). Each plugin's README says what its skills do. A project's own skills go in `.claude/skills/`.

**Frontmatter options:**
- `name`: identifier and `/slash-command` name
- `description`: when to auto-activate (critical for discovery)
- `user-invocable: false`: Claude-only (hidden from `/` menu)
- `disable-model-invocation: true`: user-only (Claude can't auto-trigger)
- `allowed-tools`: tools available without permission prompts
- `context: fork`: run in isolated subagent context
- `model`: override model when active

**When to add a skill:** When Claude should auto-discover and apply knowledge or follow a workflow without being asked. Skills are for things Claude should know to do on its own. For repeatable workflows only the user should trigger (anything with side effects, like posting PR comments or filing issues), set `disable-model-invocation: true`: a manual-only skill is invoked as `/<name>` and replaces the deprecated `commands/` layer.

### 4. `agents/`: Custom Subagents

Specialized AI workers that run in their own context window. Claude delegates to them and gets summarized results back, with zero bloat in the main conversation.

| Agent | Model | Tools | Purpose |
|-------|-------|-------|---------|
| `core:convention-checker` | Haiku | Read, Glob, Grep | Fast convention compliance audit |
| `core:migration-reviewer` | Sonnet | Read, Glob, Grep | Schema change safety review |
| `core:security-reviewer` | Opus | Read, Glob, Grep, Bash | Deep security analysis |
| `core:architecture-explainer` | Sonnet | Read, Glob, Grep | Answer why/how architecture questions, grounded in `docs/` |
| `review:review-*` (9 agents, `review` plugin) | Sonnet/Opus | Read, Glob, Grep, Bash | Area reviewers, adjudicator + adversarial validator, dispatched by the `review:pr-ci-review` skill |
| `guards:comment-pruner` | Sonnet | Read, Edit, Grep, Glob, Bash | Prune low-value comments; dispatched by the `comment-pruner` Stop hook |

**Frontmatter options:**
- `tools`: allowlist of tools (restricts to only what's needed)
- `model`: `haiku` (fast/cheap), `sonnet` (balanced), `opus` (deep reasoning)
- `memory: project`: persistent knowledge across sessions
- `isolation: worktree`: run in temporary git worktree
- `skills`: preload specific skills into subagent context
- `mcpServers`: scope MCP servers to this subagent only
- `maxTurns`: limit agentic turns

**When to add an agent:** For tasks that need deep analysis without polluting the main context, or for work that benefits from model-specific strengths (Haiku for speed, Opus for reasoning).

**Catalog:** the table above, and the README of each plugin that ships an agent.

### 5. Hooks: Deterministic Automation

Subcommands of one binary, `.claude/bin/claude-hooks <hook-name>`, that run outside the LLM loop on lifecycle events. Zero context cost, zero hallucination risk: purely deterministic.

| Hook | Event | What it does |
|------|-------|-------------|
| `quality-checks` | Stop | `FORMAT_FIX_CMD`/`LINT_CMD` on the dirty files of the session's checkout or worktree (blocks on a lint failure; runs nothing in a worker session; typecheck and tests live in `.claude/bin/claude-hooks verify`). With `DEPS_LOCKFILES` and `DEPS_DIRS` set, `worktree-create` installs nothing, and this hook, `verify` and `pre-commit` first run the step `claude-hooks ensure-deps`, which clones the main checkout's dependency folders on a lockfile match; this hook only clones, and `pre-commit` in a worker, mid-merge or mid-cherry-pick only warns when the step fails, and skips lint with a warning when only lockfiles, `project.env` or package manifests are staged ([Dependencies at the gates](../workflow.md#dependencies-at-the-gates)) |
| `convention-spot-check` | Stop | Run `spot-checks.tsv` over changed files; blocks once, silent on the re-run |
| `comment-pruner` | Stop | Dispatch the `comment-pruner` subagent when the session added net-new comments |
| `git-safety` | PreToolUse(Bash) | Block `rm -rf`, `git reset --hard`, force push, `checkout -b` on main, push to main |
| `push-gate` | PreToolUse(Bash) | Ask before a push that can create a branch on origin, and before a `gh` call that can merge; with `GITHUB_APP_ID`, deny the lead's issue, PR and comment writes |
| `frozen-paths` | PreToolUse(Edit\|Write\|NotebookEdit) | Block edits to paths matching `FROZEN_PATHS_REGEX` in a session that sets `AGENT_FROZEN_ALLOW` |
| `tool-result-size` | PostToolUse | Warn when one tool result is large enough to crowd the context |
| `protect-generated` | PreToolUse(Edit\|Write) | Block edits to paths matching `GENERATED_PATHS_REGEX` |
| `validate-file-naming` | PreToolUse(Write) | Enforce `FILE_NAMING_REGEX` on new files under this checkout |
| `post-compact-state` | SessionStart(compact) | Re-inject the session's directory, the project checkout's branch, worktrees, open PRs and their CI-review state after compaction |
| `source-check` | SessionStart | Warn when the binary was built from other sources than `tools/hooks-rs`; `bash setup.sh` replaces it |
| `pin-check` | SessionStart | Warn when the installed release tag differs from the `guards` plugin's `PIN`; the plugin's `claude-hooks-setup` installs the pinned one |
| `plugin-export <sha> <dir>` | none (run by hand) | Export one commit's `core` plugin into a new folder for a trial load and show its diff from the remote trunk; refuses a commit whose tree differs from that trunk's in a `.gitattributes`, a path a disk could write under another name, and a link out of the exported files ([Plugins](#6-plugins)) |
| `memory-lint [<dir>]` | none (run by hand) | Check the auto-memory directory: the `MEMORY.md` budget and links, each memory file listed once, its frontmatter and `[[name]]` links; exits 1 on an error, 0 on warnings alone, 2 when it cannot run. Pass `<dir>` when `autoMemoryDirectory` moves it |
| `rule-audit [--dir <transcripts>]` | none (run by hand) | Count, from local transcripts, the calls that broke or tried to break a rule, with the session ids; prints no command, path or message |
| `cost-retro [--dir <transcripts>] [--prices <file>]` | none (run by hand) | Price, from local transcripts, what sessions cost per month and per PR, by session and model, with cache reads apart and a compaction count; prints no command, path or message |
| `scheduled-run --state <dir> --prompt <file> --snapshot <program> --max-budget-usd <usd>` | none (run by hand or a scheduler) | Run one headless, read-only `claude -p` job over the time since its last accepted run; the window moves only when the output passes its checks ([`scheduled-run`](../../plugins/guards/docs/commands/scheduled-run.md)) |

**Exit codes:**
- `0`: success, continue
- `1`: error (shown to user, continues)
- `2`: **block the operation** (PreToolUse: prevents tool; Stop: feedback to Claude)

A `Stop` hook's exit-0 output never reaches the model, so an advisory `Stop` hook does nothing: block or stay silent. Each `Stop` block costs a turn, and consecutive blocks are capped. The [`guards` plugin](../../plugins/guards/README.md) wires them in its `hooks/hooks.json`, where `"onFailure": "block"` makes a hook's crash or timeout block instead of pass.

**Project profile:** hooks never hardcode a toolchain. They read `.claude/project.env` (committed), and an empty key turns its check off. `.env` (gitignored) holds personal keys. The issue tracker is recorded once for the team: `TRACKER_ID_PATTERN` (empty for GitHub Issues), which the hooks, `file-ticket` and `pr-description` read, and `docs/agents/issue-tracker.md`, which says how to use that tracker.

**When to add a hook:** For deterministic checks that should always run. If it doesn't need LLM reasoning, it's a hook.

**Catalog:** [`plugins/guards/docs/README.md`](../../plugins/guards/docs/README.md): every hook, the event it fires on, and what it does.

### 6. Plugins

`.claude-plugin/marketplace.json` publishes the plugins under `plugins/`; this repository keeps one copy of each skill and agent, so its own sessions install them as any project does. `.claude/settings.json` enables them, and each clone installs each one once, as the [Quickstart](../../README.md#quickstart) lists:

```bash
claude plugin install core --marketplace AlexisBalayre/claude-code-config --scope project
```

A plugin can carry hooks and MCP servers, which run outside the sandbox. Install from GitHub, never from a checkout: Claude Code reads a local marketplace in place, so whatever a session writes under its `plugins/` loads in your next one. A merge reaches you once it raises the version and you run `claude plugin update core@claude-code-config`, or turn on auto-update. To take releases when you choose, pin the marketplace to a [plugin tag](../how-to/adopt-the-plugins.md#pin-the-marketplace-to-a-plugin-tag).

To try a branch's edit, load an export of one commit, never a folder a session can write. From the main checkout, with `<export>` a new folder in your home directory:

```bash
test ! -e .git/commondir && git rev-parse refs/heads/feature/issue-<N>       # <sha>
.claude/bin/claude-hooks plugin-export <sha> <export>                        # shows the diff: read it
claude --plugin-dir <export>/plugins/core
```

`plugin-export` takes the trunk's commit from the remote with `git ls-remote`, since a worker writes the shared refs, and reads git with replace refs, grafts, the commit-graph and the multi-pack-index off. It writes `git archive <sha>` of `plugins/core` and `plugins/review/skills/pr-ci-review/REVIEW.md` into `<export>`, then shows what `<sha>` changes in those paths since the trunk's commit. It shows the files as text, whatever attributes or your config say; it opens no pager, so pipe it into one to scroll. Since a terminal can hide or reorder a line, it shows each backslash as `\\`, each other character outside printable ASCII, tabs included, as `\uXXXX` (two of them for a character beyond U+FFFF), and each byte that is not UTF-8 as `\xNN`. The file names in its refusals and what `git` and `tar` write to stderr show the same way. `git archive` applies the `.gitattributes` of the commit it exports, which can substitute commit text into a file (`export-subst`) or run a filter driver on it, even under `--attr-source`, so the command refuses a `<sha>` whose tree differs from the trunk's in any `.gitattributes`; merge the trunk into a branch that is only behind it. A link could lead to a file that changes after you read the diff, so it also refuses one in those paths unless its target is leading `../` steps and then the path of a file the export holds. A disk could also write a path elsewhere than the diff names it, and macOS takes two names that differ only in case for one, so it refuses a path there unless each part is printable ASCII, not empty, `.` or `..`, not ending in a dot or a space and free of `\ : * ? " < > |`, the tree lists the folder it is in, and no other path equals it once lowercased. A branch that adds a file with a non-ASCII name to those paths is refused. It also refuses a ref name or short id for `<sha>`, an `<export>` that holds files or sits in the checkout, a run from a worktree and a `.git/commondir`. A `.gitattributes` the trunk already holds, `.git/info/attributes` and your own git config still apply to the export. The diff compares the two trees, so no merge base a worker steers can empty it. A worker also writes the object store, the shared refs and the shallow file, so these steps narrow the risk without closing it ([`lead`](../../plugins/guards/skills/lead/PROTECTED-WRITES.md), The trunk's commit): do not load the branch of a worker you do not trust.

A change under `plugins/<name>/`, or to a file a plugin links to, raises `version` in that plugin's `plugin.json`: `claude-hooks check-plugins` refuses it otherwise, and refuses a skill or agent missing from `.claude-plugin/shipped.txt`, or a name that two plugins, or a plugin and `.claude/`, both hold. In the repository the size limits name, it also refuses a line under `plugins/` naming an `AGENTS.md` section `claude-hooks init` does not write. Every marketplace entry is a folder of this repository. A repository without that file is not checked.

The same check caps the size of the files an agent loads. A `limit <bytes> <target>` line of `shipped.txt` names a kind (`skill`, its `SKILL.md` alone and not the files beside it; `agent`; `description`, one a model is shown) or a file's path, whose own limit replaces its kind's. A `limits-for <owner>/<name> <id>` line holds the limits to that repository, so that a fork is not held to them. The id is the repository's number on GitHub, the `id` its REST API returns: in CI, a run fails when only the id or only origin's name matches, so that renaming the repository cannot switch the limits off. A run prints each limit line that differs from the base's, since a PR can raise its own.

### 7. `settings.json`: Permissions & Plugins

Shared project configuration. Contains:
- **`permissions.allow`**: pre-approved tool patterns (the worktree, verify and gate-lock commands, git, MCP tools; `/guards:setup-project` adds the project's commands)
- **`permissions.deny`**: explicitly blocked operations (force push, hard reset, rm -rf, reading secrets, editing settings and shell rc files outside the project)
- **`permissions.ask`**: operations that need the user each time (merge, rebase, branch deletion, git flags that run a command or write a file)
- **`extraKnownMarketplaces`** and **`enabledPlugins`**: this template's marketplace and Matt Pocock's, pinned to a tag, and the plugins a session loads. No `hooks` key: the `guards` plugin wires them

A rule matches the command's text and `*` matches any text, so these rules back up the hooks and miss some spellings. They also catch a command that only quotes one of these words, such as a commit message.

- `git -C * rebase*` asks: the `git -C` form of `git rebase`.
- `git -C * stash drop*` asks: the `git -C` form of `git stash drop`.
- `git -C * stash clear*` asks: the `git -C` form of `git stash clear`.
- `git -C * worktree remove*` asks: the `git -C` form of `git worktree remove`.
- `gh pr close*` asks.
- `gh api*-X DELETE*` asks.
- `gh api*-XDELETE*` asks: the same flag with no space.
- `gh api*--method DELETE*` asks.
- `gh api*--method=DELETE*` asks: the same flag with `=`.
- `cp * *.claude/settings*` asks before a copy onto a settings file, which the `Edit` deny does not cover.
- `mv *.claude/settings*` asks before a move onto or away from a settings file.
- `git worktree remove*--force*` is denied.
- `git worktree remove* -f*` is denied: the short form of `--force`.
- `git -C * worktree remove*--force*` is denied.
- `git -C * worktree remove* -f*` is denied.

**`settings.local.json`** (gitignored) extends this with personal preferences: additional MCP servers, machine-specific permissions, etc. Copy [`settings.local.json.example`](../../plugins/guards/skills/setup-project/settings.local.json.example) to `.claude/settings.local.json` to start; it is merged on top of `settings.json`, never replacing it. The example asks before an issue tracker's MCP write tools, matched by verb (`save_*`, `update_*`, `delete_*`, `create_*`).

---

## Decision Framework

| I want... | Use... |
|-----------|--------|
| Every AI agent to always know this | `AGENTS.md` (Claude-only lines go in `CLAUDE.md`) |
| Claude to know this when editing specific files | `rules/` with `paths:` |
| Claude to auto-discover and use this knowledge | `skills/` |
| A workflow I trigger explicitly | `skills/` with `disable-model-invocation: true` |
| Isolated analysis that won't bloat context | `agents/` |
| A check that runs every time, deterministically | a hook |
| External service access | MCP (`.mcp.json`) |

---

## Adding New Extensions

### New rule
1. Write the full convention doc at `docs/conventions/<area>.md` (obligations only)
2. Give the doc `paths:` frontmatter, then link it: `ln -s ../../docs/conventions/<area>.md .claude/rules/<area>-conventions.md`

### New skill
In this repository, a new skill or agent goes under a plugin, is listed in `.claude-plugin/shipped.txt` and raises the plugin's version. In a project:

1. Create `.claude/skills/<name>/SKILL.md` with `name` and `description` frontmatter
2. Write the full workflow/knowledge content
3. Set `user-invocable: false` if Claude-only, `disable-model-invocation: true` if user-only

### New agent
1. Create `.claude/agents/<name>.md` with `name`, `description`, and `tools`
2. Choose `model` based on task complexity (haiku/sonnet/opus)
3. Restrict `tools` to minimum needed

### New hook
1. Add its module under `tools/hooks-rs/src/` and its arm in `main.rs`
2. Wire `"$CLAUDE_PROJECT_DIR"/.claude/bin/claude-hooks <name>` in `plugins/guards/hooks/hooks.json` under the appropriate event, with `onFailure: block` on a `PreToolUse` hook
3. Use exit code `2` to block operations
4. Describe it in `plugins/guards/docs/commands/<name>.md`, with an index line in `plugins/guards/docs/README.md`
5. Installed from the marketplace, the plugin runs the release its `PIN` names: a new subcommand works there only once a release ships it and `PIN` moves to that release
