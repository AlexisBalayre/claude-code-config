# Adopt the plugins

Wire the `review` and `guards` plugins into your own repository. Do the steps in order; each names the file it creates and says whether you copy it from this template or write it.

The plugins carry skills, agents and hooks. They cannot carry project files: `.claude/project.env`, `docs/conventions/`, workflows, git hooks, permissions and sandbox settings stay with you ([ADR 0001](../adr/0001-ship-the-library-as-plugins.md)). This guide covers those files.

Already run the template's own copy of these files? See [Move to the plugins](move-to-the-plugins.md) instead.

## 1. Install the plugins

Install lines, project scope, updates and pinning: [README, "Updates and pinning"](../../README.md). Nothing is repeated here.

Creates: `.claude/settings.json` entries (`extraKnownMarketplaces`, `enabledPlugins`), written by `claude plugin install --scope project`.

## 2. `.claude/project.env`

Copy `.claude/project.env` from this template and fill the keys for your stack. An empty value turns off the check that uses it, so the file runs harmlessly half filled. The minimum for `guards` is:

```bash
SOURCE_EXTENSIONS="ts tsx js"      # files that trigger the Stop hooks
LINT_CMD="npx eslint"              # run on the changed source files
TYPECHECK_CMD="npx tsc -b"         # run by claude-hooks verify before a push
TEST_CMD="pnpm test"               # run by claude-hooks verify before a push
GIT_TRUNK=main                     # your default branch
```

The values above are examples for a TypeScript project; use your own commands. `review` reads the same file, so what the reviewers enforce follows it. The comments in the template's file say what each other key does.

Creates: `.claude/project.env`, copied then edited.

## 3. `docs/conventions/`

The reviewers and the convention checks read your project's own rules: they take no rule from the plugin. Write one file per area, for example `docs/conventions/core.md`, and map paths to files in a table under a `## Conventions` heading in your `AGENTS.md` (this template's table is the model: area, paths, conventions file).

To change what a reviewer enforces, write it in the convention file. A project agent file does not override a plugin agent: the plugin's skill dispatches `review:review-security` by its namespaced name, and a file named `.claude/agents/review-security.md` is only a second agent that nothing calls.

Creates: `docs/conventions/<area>.md` (written) and the `## Conventions` table in `AGENTS.md` (written).

## 4. The review workflow

`/review:pr-ci-review` needs three things around it: a deterministic preflight, a `--json-schema` for its record, and a poster that writes the result to the PR. The model has no write channel to the PR, and the preflight and poster are what make that safe.

1. Copy `tools/review/` from this template into your project, whole. It holds the preflight, the schema and the poster.
2. Copy `.github/workflows/claude-code-review.yml` and adapt it: the pinned action SHAs stay, the owner-only `if:` is yours to widen (see the README, "The CI review pipeline").
3. Set up the GitHub App, the `CLAUDE_CODE_OAUTH_TOKEN` secret and the metrics branch with the three commands in the same README section.

What makes the plugin safe to run is a subset of that workflow, and it is the part that differs from running `review` in your own session. The review plugin comes from the default branch, never from the pull request, so a PR cannot change the reviewer that judges it:

<!-- drift: .github/workflows/claude-code-review.yml -->
```yaml
      - name: Set the review plugin aside
        env:
          DEFAULT_BRANCH: ${{ github.event.repository.default_branch }}
        run: |
          git archive "origin/$DEFAULT_BRANCH" plugins/review | tar -x -C "$RUNNER_TEMP"
          chmod -R a-w "$RUNNER_TEMP/plugins/review"
```

This assumes `plugins/review` is a folder in your project, so copy it from this template and keep it in step with the release you pin. An installed plugin is a copy in a cache outside the checkout, which `git archive` cannot read.

The action then loads it with `--plugin-dir`:

<!-- drift: .github/workflows/claude-code-review.yml -->
```yaml
            --allowedTools "Glob,Grep"
            --plugin-dir "${{ runner.temp }}/plugins/review"
            --json-schema '${{ steps.gen-schema.outputs.schema }}'
```

The prompt of that step is `/review:pr-ci-review`, followed by the pull request number and the preflight's outputs. A pull request that edits the workflow cannot be reviewed until it merges (README, "The CI review pipeline").

Creates: `.github/workflows/claude-code-review.yml` (copied, then edited) and `tools/review/` (copied).

## 5. Managed settings that lock the review

`pr-ci-review` carries `allowed-tools` grants and reads untrusted PR text, so the run must be locked. The workflow writes managed settings, which no file in the pull request can widen, before the action starts. Copy the file the template's `Lock the review's permissions` step writes, as it is:

<!-- drift: .github/workflows/claude-code-review.yml -->
```json
{
  "allowManagedPermissionRulesOnly": true,
  "allowManagedHooksOnly": true,
  "disableAutoMode": "disable",
  "permissions": {
    "defaultMode": "dontAsk",
    "disableBypassPermissionsMode": "disable",
    "allow": [
      "Skill",
      "StructuredOutput",
      "Bash(gh pr diff*)",
      "Bash(gh pr view*)",
      "Bash(gh issue view*)",
      "Bash(git diff *)",
      "Bash(git status*)",
      "Bash(git log*)",
      "Bash(git show*)",
      "Bash(git rev-parse*)",
      "Bash(git rev-list*)",
      "Bash(git merge-base*)"
    ],
    "deny": [
      "Edit",
      "Write",
      "NotebookEdit",
      "Bash(git *--output*)",
      "Bash(gh issue view*/*)",
      "Bash(gh pr view*/*)",
      "Bash(gh pr diff*/*)",
      "Bash(gh issue view*@*)",
      "Bash(gh pr view*@*)",
      "Bash(gh pr diff*@*)"
    ]
  },
  "sandbox": {
    "enabled": true,
    "failIfUnavailable": true,
    "allowUnsandboxedCommands": false,
    "autoAllowBashIfSandboxed": false,
    "network": {
      "allowedDomains": ["api.github.com"],
      "allowManagedDomainsOnly": true
    }
  }
}
```

In the workflow it is written to `/etc/claude-code/managed-settings.json` with `sudo tee`, in the `Lock the review's permissions` step. Do not run `review` in a session that holds your credentials without a lock like this.

Creates: `/etc/claude-code/managed-settings.json` on the runner, written by the workflow step (copied from the template's step).

## 6. `guards`

`guards` runs the project's `.claude/bin/claude-hooks` from the hooks it ships, outside the sandbox. Whoever can write that file controls what runs, so deny writes to it in `.claude/settings.json`:

```json
{
  "permissions": {
    "deny": ["Edit(/.claude/bin/**)"]
  }
}
```

The Edit and Write tools ignore the sandbox, so this rule is needed in addition to a sandbox deny on `.claude/bin`. Install `guards` at project scope only, and keep the binary out of git (add `.claude/bin/` to `.gitignore`). Trust notes: the [`guards` README](../../plugins/guards/README.md).

Creates: the `permissions.deny` entry in `.claude/settings.json` (written) and the `.gitignore` line (written).

### The binary

> **PLACEHOLDER, not final.** The step that installs `.claude/bin/claude-hooks` and checks it against the release pinned in the plugin comes from #294 (a setup script at `plugins/guards/scripts/claude-hooks-setup` and a pin check) and is not merged. This section is replaced when it lands. Until then the hooks that block (git, push, frozen and generated paths, file names) refuse every call, so do not enable `guards` in a project before the binary is in place.

## 7. What stays with you

These are never installed by a plugin; set them up yourself if you want them: the git `pre-commit` and `pre-push` hooks, other workflows, permissions, the sandbox, `env`, `statusLine` and `.claude/rules/`.

## Check the guide against the workflow

The three marked blocks above are excerpts of `claude-code-review.yml`. The test `adopt_the_plugins` in `tools/hooks-rs/tests` fails when a marked block no longer matches the workflow line for line, so a change to the workflow updates this page in the same pull request.
