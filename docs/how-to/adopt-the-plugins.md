# Adopt the plugins

Wire the `review` and `guards` plugins into your own repository. Do the steps in order; each names the file it creates and says whether you copy it from this template or write it.

The plugins carry skills, agents and hooks. They cannot carry project files: `.claude/project.env`, `docs/conventions/`, workflows, git hooks, permissions and sandbox settings stay with you ([ADR 0001](../adr/0001-ship-the-library-as-plugins.md)). This guide covers those files.

Already run the template's own copy of these files? See [Move to the plugins](move-to-the-plugins.md) instead.

## 1. Install the plugins

Install lines, project scope, updates and pinning: [README, "Updates and pinning"](../../README.md). Nothing is repeated here.

Creates: `.claude/settings.json` entries (`extraKnownMarketplaces`, `enabledPlugins`), written by `claude plugin install --scope project`.

`lead-board`, from the same marketplace, is optional: the PR board and inbox delivery of a [lead session](run-a-lead-and-workers.md). It needs `guards` and its binary. It acts only in the lead, a session `claude-hooks lead` started or one where you typed `/guards:lead`, and there it runs `.claude/bin/claude-hooks` outside the sandbox.

### Pin the marketplace to a plugin tag

A plugin release is a tag `<plugin>--vX.Y.Z` on the commit of `main` that raised that plugin's version ([ADR 0004](../adr/0004-a-project-is-a-layer-and-releases-are-tagged.md)). The repository's Tags page lists them, newest first. A pin is on the marketplace, so one tag fixes every plugin at that commit: the newest tag holds every release before it.

To pin, add the marketplace at the tag before the first install:

```bash
claude plugin marketplace add AlexisBalayre/claude-code-config#core--v1.2.1
claude plugin marketplace list --json
```

The second command must show the tag as that marketplace's `ref`. A marketplace you already added keeps its ref: run `claude plugin marketplace remove claude-code-config`, undo what that changed in `.claude/settings.json`, then add it at the tag and install the plugins again. Commit the `ref` under `extraKnownMarketplaces`, so that every clone takes the same release:

```json
"claude-code-config": {
  "source": { "source": "github", "repo": "AlexisBalayre/claude-code-config", "ref": "core--v1.2.1" }
}
```

`bash setup.sh --plugins` reads that `ref`: it adds the marketplace at the tag before it installs, and stops when the machine has the marketplace at another ref.

### The `guards` binary

Until `.claude/bin/claude-hooks` is there, the hooks that block (git, push, frozen and generated paths, file names) refuse every call, including those you make in steps 2 to 7. So if you installed `guards`, install the binary before you use Claude Code in the project, but after step 2: the script hashes the `LINT_CMD`, `INSTALL_CMD`, `DEPS_LOCKFILES` and `DEPS_DIRS` lines of `.claude/project.env` into the git hooks, which refuse to run once those lines change, so copy and fill that file first, in your editor. Then run the plugin's setup script in a plain terminal, not through a session's Bash tool, from the git root:

```bash
sh <plugin dir>/scripts/claude-hooks-setup
```

`<plugin dir>` is the folder Claude Code installed `guards` to. The script downloads the release named in the plugin's `PIN` to `.claude/bin/claude-hooks`, records the tag beside it, and writes the git `pre-commit` and `pre-push` hooks, leaving any hook that is not its own alone. It refuses to run elsewhere than the git root. Rerun it after the pin moves and whenever the `LINT_CMD`, `INSTALL_CMD`, `DEPS_LOCKFILES` or `DEPS_DIRS` lines change, and see the [`guards` README](../../plugins/guards/README.md) for what the git hooks pin and for a `core.hooksPath` outside the git directory.

The `pre-push` hook it writes does not run `claude-hooks verify`: it only looks for a stamp of a green verify on the pushed tree, and refuses the push without one. So every push is: commit, run `.claude/bin/claude-hooks verify`, then `git push`. Run those three in your own terminal, not in a sandboxed session: step 6 denies a session started in the main checkout writes to the git directory, where git and `verify` write.

Creates: `.claude/bin/claude-hooks` and `.claude/bin/claude-hooks.tag` (downloaded, not copied or written by hand) and the git `pre-commit` and `pre-push` hooks (written by the script).

## 2. `.claude/project.env`

Copy `.claude/project.env` from this template and fill the keys for your stack. An empty value turns off the check that uses it, so the file runs harmlessly half filled. The minimum for `guards` is:

```bash
SOURCE_EXTENSIONS="ts tsx js"
FORMAT_FIX_CMD="npx eslint --fix"
LINT_CMD="npx eslint"
GIT_TRUNK=main
```

`SOURCE_EXTENSIONS` lists the files that trigger the Stop hooks, `FORMAT_FIX_CMD` and `LINT_CMD` run on the changed source files, and `GIT_TRUNK` is your default branch. Add `TYPECHECK_CMD` and `TEST_CMD` for `claude-hooks verify`, which you run before each push (step 1). The values are examples for a TypeScript project; use your own commands. Put no comment after a value: the binary keeps it in the value, so a comment on the same line breaks the key. `review` reads the same file, so what the reviewers enforce follows it. The comments in the template's file say what each other key does.

`guards` runs `FORMAT_FIX_CMD` and `LINT_CMD` outside the sandbox, with the config files they load and the tools they resolve (`eslint.config.js`, `package.json`, `node_modules/.bin`). Step 6 says what that means for a sandboxed session.

Creates: `.claude/project.env`, copied then edited.

## 3. `docs/conventions/`

The reviewers and the convention checks read your project's own rules: they take no rule from the plugin. Write one file per area, for example `docs/conventions/core.md`, and map paths to files in a table under a `## Conventions` heading in your `AGENTS.md` (this template's table is the model: area, paths, conventions file).

To change what a reviewer enforces, write it in the convention file. A rule every CI reviewer must read, whatever files a change touches, such as your security controls, goes in `.claude/review-manifest.md` instead: CI reads it from the default branch. A project agent file does not override a plugin agent: the plugin's skill dispatches `review:review-security` by its namespaced name, and a file named `.claude/agents/review-security.md` is only a second agent that nothing calls.

A reviewer gets a convention doc only when it reads a file in the doc's area, and the doc reaches it through a rule, so three more files are needed:

- Start each convention doc with a `paths:` frontmatter that lists its globs.
- Link `.claude/rules/<area>-conventions.md` to exactly `../../docs/conventions/<area>.md`, as this template's `.claude/rules/` does. Without the link, Claude Code never injects the doc.
- Have a root `CLAUDE.md` that imports `AGENTS.md` (a line `@AGENTS.md`), so the `## Conventions` table is in context.

Creates: `docs/conventions/<area>.md` (written), the `## Conventions` table in `AGENTS.md` (written), `.claude/rules/<area>-conventions.md` (a symbolic link, made with `ln -s`) and `CLAUDE.md` (written).

## 4. The review workflow

`/review:pr-ci-review` needs three things around it: a deterministic preflight, a `--json-schema` for its record, and a poster that writes the result to the PR. The model has no write channel to the PR, and the preflight and poster are what make that safe.

To run the review without copying any of it, call the workflow from yours instead: [Use the CI review from another repository](use-the-ci-review.md). The rest of this section is for a copy that you edit.

1. Copy `tools/review/` from this template into your project, whole. It holds the preflight, the schema and the poster.
2. Copy `.github/workflows/claude-code-review.yml` and adapt it: the pinned action SHAs stay, it runs for the repository owner only unless the repository variable `REVIEW_ALLOW_WRITE_ACTORS` is `true` (see the README, "The CI review pipeline").
3. Set up the GitHub App, the `CLAUDE_CODE_OAUTH_TOKEN` secret and the metrics branch with the three commands in the same README section.

What makes the plugin safe to run is a subset of that workflow, and it is the part that differs from running `review` in your own session. The review plugin comes from the default branch, never from the pull request, so a PR cannot change the reviewer that judges it:

<!-- drift: .github/workflows/claude-code-review.yml -->
```yaml
      - name: Set the review plugin aside
        env:
          DEFAULT_BRANCH: ${{ github.event.repository.default_branch }}
          TEMPLATE_REPOSITORY: ${{ job.workflow_repository }}
          TEMPLATE_SHA: ${{ job.workflow_sha }}
        run: |
          from=. ref="refs/remotes/origin/$DEFAULT_BRANCH"
          if [ -n "$TEMPLATE_REPOSITORY" ] && [ "$TEMPLATE_REPOSITORY" != "$GITHUB_REPOSITORY" ]; then
            from="$RUNNER_TEMP/template" ref="$TEMPLATE_SHA"
          fi
          git -C "$from" archive "$ref" plugins/review | tar -x -C "$RUNNER_TEMP"
          chmod -R a-w "$RUNNER_TEMP/plugins/review"
```

This assumes `plugins/review` is a folder in your project, so copy it from this template and keep it in step with the release you pin. An installed plugin is a copy in a cache outside the checkout, which `git archive` cannot read.

The action then loads it with `--plugin-dir`:

<!-- drift: .github/workflows/claude-code-review.yml -->
```yaml
            --allowedTools "Glob,Grep"
            --strict-mcp-config
            --plugin-dir "${{ runner.temp }}/plugins/review"
            --json-schema '${{ needs.review-gate.outputs.schema }}'
```

The prompt of that step is `/review:pr-ci-review`, followed by the pull request number and the preflight's outputs. A pull request that edits the workflow cannot be reviewed until it merges (README, "The CI review pipeline").

Creates: `.github/workflows/claude-code-review.yml` (copied, then edited), `tools/review/` (copied) and `plugins/review/` (copied, kept in step with the release you pin).

## 5. Managed settings that lock the review

`pr-ci-review` carries `allowed-tools` grants and reads untrusted PR text, so the run must be locked. The workflow writes managed settings, which no file in the pull request can widen, before the action starts. Copy the file the template's `Lock the review's permissions` step writes, as it is:

<!-- drift: .github/workflows/claude-code-review.yml -->
```json
{
  "allowManagedPermissionRulesOnly": true,
  "allowManagedHooksOnly": true,
  "disableAutoMode": "disable",
  "strictKnownMarketplaces": [],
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
      "Read(./.claude-pr/**)",
      "Read(./.claude-pr-agents/**)",
      "Read(//proc/**)",
      "Read(//sys/**)",
      "Bash(git *--output*)",
      "Bash(gh issue view*/*)",
      "Bash(gh pr view*/*)",
      "Bash(gh pr diff*/*)",
      "Bash(gh issue view*@*)",
      "Bash(gh pr view*@*)",
      "Bash(gh pr diff*@*)",
      "Bash(gh pr view*comments*)",
      "Bash(gh pr view*eviews*)",
      "Bash(gh pr view* -c*)"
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

The same step then adds what only the run knows: it denies writes to the checkout's `.git/hooks`, `.git/config` and `.git/info`, and `gh issue view` of the PR's own number (`PR_NUMBER`, from the step's `env`), which would read the comments the conversation file holds:

<!-- drift: .github/workflows/claude-code-review.yml -->
```bash
          lock=/etc/claude-code/managed-settings.json
          jq --arg git "$GITHUB_WORKSPACE/.git" '.sandbox.filesystem.denyWrite = [$git + "/hooks", $git + "/config", $git + "/info"]' "$lock" > "$RUNNER_TEMP/paths.json"
          jq --arg pr "$PR_NUMBER" '.permissions.deny += ["Bash(gh issue view* \($pr))", "Bash(gh issue view* \($pr) *)"]' "$RUNNER_TEMP/paths.json" > "$RUNNER_TEMP/lock.json"
          sudo cp "$RUNNER_TEMP/lock.json" "$lock"
```

Two steps go with the lock, both run from `tools/review/bin/`: `Pin Claude Code` downloads a pinned release, which may be newer than the one the action would install, and checks its sha256, and `Probe the sandbox` fails the run, before the review is billed, when the sandbox cannot start, lets a write into one of those three, or the session's `git` accepts `push`, `config` or `-C`. A `gh` refused because `api.github.com` resolved to loopback is first tried three more times over 90 seconds, and the step then prints what the runner itself resolves for that host. Both the probe and the review start the pinned binary through `claude-guarded.sh`, which puts `git-guard/git` first on the session's `PATH`: that wrapper allows only the lock's seven git verbs, inside the checkout. Copy both steps, the action's `path_to_claude_code_executable` input and `DISABLE_AUTOUPDATER` in its `settings`, with the lock. A bump of the action SHA means checking the pinned URL and hash against it, and changing `PINNED_ACTION_SHA`.

Creates: `/etc/claude-code/managed-settings.json` on the runner, written by the workflow step (copied from the template's step).

## 6. `guards`

`guards` runs the project's `.claude/bin/claude-hooks` from the hooks it ships, and the commands in `.claude/project.env`, outside the sandbox. Whoever can write those files controls what runs, so deny writes to them twice: with a sandbox deny, for the commands a session runs, and with an `Edit` deny, since the Edit and Write tools ignore the sandbox. Also deny the git directory, which holds the git hooks and the copy of the binary that each hook runs. `Edit(/.git)` covers the path itself and `Edit(/.git/**)` what is inside it. These denies cover a session started in the main checkout. They do not cover linked worktrees (`.worktrees/<name>`, with their `.git` files), and for a session started in a linked worktree they do not cover the shared git directory, which holds the git hooks and the binary copy. What a session writes there can run with your rights. A project that runs sandboxed sessions in or next to linked worktrees sets those paths in managed settings (their location depends on the OS) or accepts that risk. The paths there are absolute: in `permissions.deny` an absolute path takes two leading slashes (`Edit(//<abs>)` and `Edit(//<abs>/**)`), and in `sandbox.filesystem.denyWrite` it is plain `<abs>`. Take the shared git directory from `git rev-parse --path-format=absolute --git-common-dir`; the `.worktrees` folder sits in the main checkout, the parent of that directory. The `denyWrite` entries hold only while the sandbox is on and cannot be bypassed: `failIfUnavailable` makes a sandbox that cannot start stop the session instead of running unsandboxed, `allowUnsandboxedCommands` set to `false` stops a session retrying a command outside it, and a command in `sandbox.excludedCommands` (from any settings file) runs outside it, so leave `git` and your package manager off that list. In `.claude/settings.json`:

```json
{
  "permissions": {
    "deny": ["Edit(/.claude/bin/**)", "Edit(/.claude/project.env)", "Edit(/.git)", "Edit(/.git/**)"]
  },
  "sandbox": {
    "enabled": true,
    "failIfUnavailable": true,
    "allowUnsandboxedCommands": false,
    "filesystem": {
      "denyWrite": ["./.claude/bin", "./.claude/project.env", "./.git"]
    }
  }
}
```

These denies narrow the risk and do not close it. The hooks run content of the checkout outside the sandbox: the config files of your lint and format commands (`eslint.config.js` is JavaScript that ESLint runs, and `package.json` and other tool configs work the same way) and the tools those commands resolve (`npx` prefers `node_modules/.bin/eslint`). A longer deny list does not cover them, since your sessions must be able to edit your own source and config. What a session writes there runs unsandboxed at the end of the turn that wrote it: the `Stop` hook runs `FORMAT_FIX_CMD` and `LINT_CMD` on the changed source files before you can review them. So do not treat the sandbox as a boundary for what these hooks execute. If you do not trust a session, leave both commands empty for it. Because the denied git directory blocks commits from a sandboxed session in the main checkout, commit, verify and push from your own terminal, and read the diff first: the commit hooks and `verify` then run your commands on what the session wrote, with your own rights.

Install `guards` at project scope only, and keep the binary out of git (add `.claude/bin/` to `.gitignore`). Trust notes: the [`guards` README](../../plugins/guards/README.md).

Creates: the `permissions.deny` entries, the `sandbox.enabled`, `failIfUnavailable` and `allowUnsandboxedCommands` keys and the `sandbox.filesystem.denyWrite` entries in `.claude/settings.json` (written), and the `.gitignore` line (written).

## 7. What stays in your project

No plugin installs these, and no plugin update changes them:

- `.claude/settings.json`: permissions, the sandbox, `env`, `statusLine`, the marketplaces and `enabledPlugins`.
- `.claude/project.env`: your commands, paths and trunk.
- `docs/conventions/` and its links in `.claude/rules/`.
- Workflows and git hooks.
- Your own skills, agents and hooks, and `.claude/review-manifest.md`, `.claude/spot-checks.tsv` and `.claude/worker/` when you have them.

Why each is there: [The `.claude/` directory](../explanation/claude-directory.md).

## Check the guide against the workflow

The four marked blocks above are excerpts of `claude-code-review.yml`. The test `adopt_the_plugins` in `tools/hooks-rs/tests` fails when a marked block is no longer a run of lines of the workflow (indentation and blank lines are ignored), so a change to the workflow updates this page in the same pull request.
