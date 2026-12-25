# Architecture (Reference)

The shape of this project: its components, where they live, and how a request or job flows
through them. This page describes *what is*; rationale belongs in [`explanation/`](../explanation/)
and hard-to-reverse decisions in [`adr/`](../adr/README.md). Coding rules live in the area docs in
[`conventions/`](../conventions/). The `core:architecture-explainer` subagent grounds its answers here.

A Claude Code configuration with no running service: plugins and template files that other
repositories take, a Rust command-line program their hooks and sessions run, and a PR review that
runs in GitHub Actions.

## Topology

```
user ──▶ lead session ──worker-launch──▶ worker sessions (one issue, one worktree, sandboxed)
             │            messages, grants        │
             │                                    │ git push, gh
             ▼                                    ▼
   claude-hooks (hooks and subcommands) ──▶ git, state directory      GitHub PR
                                                                          │
                              GitHub Actions: gate ──▶ model ──▶ poster ──▶ metrics branch
```

## Components

| Component | Path | Owns | Holds state? |
| :-------- | :--- | :--- | :----------- |
| Plugins | `plugins/{core,review,guards,engineering,lead-board}/`, listed in `.claude-plugin/` | skills, agents and hook wiring a project installs | no |
| `claude-hooks` | `tools/hooks-rs/` | the session hooks, the git hooks, the gates and the lead and worker commands, one subcommand each ([docs](../../plugins/guards/docs/README.md)) | yes: the state directory and records under `.git` |
| Worker files | `plugins/guards/worker/` | the prompt, settings and tmux configuration a worker starts with | no |
| Review tooling | `tools/review/` | the preflight, the record schema, the poster and the metrics ([design](../../tools/review/README.md)) | yes: the `ci/review-metrics` branch |
| Workflows | `.github/workflows/` | the CI review, the repository's own checks and the three release workflows | no |
| Project files | `.claude/`, `setup.sh`, `scripts/` | this repository's own settings and profile, and what a copy runs to install or update | no |
| Skeletons | `skeleton/` | the blank docs a template release ships ([releases](../workflow.md#template-releases)) | no |

The state directory is `~/.agent-work/<checkout>`, outside the repository: handoffs, grants, launch
files and the lead's store.

## Directory layout

```
.
  .claude-plugin/   the marketplace and the list of what each plugin ships
  .claude/          settings, project.env and the convention rule links
  .github/          workflows and CODEOWNERS
  plugins/          the five plugins
  tools/hooks-rs/   the claude-hooks crate and its tests
  tools/review/     the review scripts (src/, bin/, test/, eval/)
  scripts/          upstream-sync.sh
  skeleton/         blank forms of the docs this repository fills
  docs/             conventions, reference, explanation, how-to, ADRs, glossary
```

How `.claude/`, the plugins and the docs load into a session:
[The `.claude/` directory](../explanation/claude-directory.md).

## Request and data flow

### Path A: a tool call in a session

1. Claude Code raises an event that `plugins/guards/hooks/hooks.json` wires to
   `.claude/bin/claude-hooks <name>`, with a JSON payload on stdin.
2. A `PreToolUse` guard (`git-safety`, `push-gate`, `frozen-paths`, `protect-generated`,
   `validate-file-naming`) refuses, asks or stays silent. A guard that fails blocks the call.
3. At `Stop`, `quality-checks`, `convention-spot-check` and `comment-pruner` look at the files the
   session changed.

### Path B: an issue from worker to merge

1. The lead runs `worker-launch`, which creates the worktree and starts a sandboxed session on the
   issue.
2. Sandboxed Bash calls run unasked unless a deny rule or a hook stops them. `worker-permission`
   decides a call Claude Code asks permission for: it allows a short list, refuses some outright, and
   leaves the rest to a grant, which the lead writes with `grant allow` on the user's word
   ([how-to](../how-to/run-a-lead-and-workers.md)).
3. Changes to files the sandbox denies go to the state directory as drafts, which the lead installs.
4. `verify` runs the gates on the committed tree and records it; the git `pre-push` hook refuses a
   tree without that record.
5. The PR gets the CI review (path C). `ready-check` and `board` read its state; the user merges.

### Path C: a CI review round

1. `claude-code-review.yml` admits the actor, then the gate job runs the preflight: full or
   incremental, or no round at all.
2. The model job runs `/review:pr-ci-review` under managed settings that leave it no write channel,
   and emits a structured record.
3. The poster job writes the inline comments, the summary comment and the `claude-review` status.
4. A fourth job appends the run's record to `ci/review-metrics`, which `review-retro` reads.

### Path D: a change reaching another repository

A new project installs the plugins and runs `/guards:setup-project`, which has `claude-hooks init`
create its `AGENTS.md`, conventions and `project.env` from the templates in
`tools/hooks-rs/src/init/`, then fills them
([ADR 0007](../adr/0007-set-a-project-up-from-the-installed-plugins.md)). A template release ships
`skeleton/` instead. A test requires each line of `init`'s `AGENTS.md`, `core.md` and `testing.md`
to start a line of its twin there; `project.env` is `init`'s alone, and the security model,
architecture page and glossary are `skeleton/`'s alone. Changes then reach a new project, or an
existing copy, this way:

1. Plugins: a merge to `main` that raises a plugin's `version` is its release, and
   `plugin-tag.yml` tags it for projects that pin.
2. Binary: `release.yml` builds `claude-hooks` per platform and publishes a `vX.Y.Z` release.
   `claude-hooks-setup` fetches the plugin's pinned one; `setup.sh` the latest, or the one a copy's
   `.claude/template.lock` names.
3. Template files: `template-release.yml` tags `template-vX.Y.Z`, which `template-sync` merges into
   an existing copy. `scripts/upstream-sync.sh` merges `main` into a private fork or mirror.
4. CI review: another repository calls the workflow from its own
   ([how-to](../how-to/use-the-ci-review.md)).

## External dependencies

| Dependency | Used for | Accessed from | Failure behaviour |
| :--------- | :------- | :------------ | :---------------- |
| git | every repository read and write | `claude-hooks`, the review scripts | a guard that cannot decide refuses |
| GitHub (`gh`, API, Actions) | PRs, statuses, releases, the CI review | `claude-hooks`, workflows, `tools/review` | a review run that dies posts "not reviewed" |
| Claude Code and the Claude API | the sessions and the review model | `lead`, `worker-launch`, the review workflow | a failed or cut-off run is no verdict |
| GitHub releases | the `claude-hooks` binary | `claude-hooks-setup`, `setup.sh` | `setup.sh` builds from source when the crate is present |
| tmux | the workers' terminals | `worker-tmux`, `worker-launch` | the command fails |
| npm and crates.io | dependencies of `tools/review` and the crate | `verify`, CI | the gate fails |
| `mattpocock-skills` | general engineering skills | installed from `mattpocock/skills` at a tag ([ADR 0003](../adr/0003-install-matt-pococks-plugin-at-a-tag.md)) | the skills are absent |

## Deployment topology

Not deployed. It is distributed: plugins from this repository's marketplace, `claude-hooks` binaries
(Linux x86_64 and aarch64, macOS arm64 and x86_64) from its releases, template files from its tags,
and the reusable review workflow. Sessions run on the user's machine; the review runs on GitHub's
runners.
