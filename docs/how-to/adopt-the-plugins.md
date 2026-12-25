# Adopt the plugins

Set your own repository up from the installed plugins. No file of this template is copied by hand.

The plugins carry skills, agents and hooks. They cannot carry project files: `.claude/project.env`, `docs/conventions/`, workflows, git hooks, permissions and sandbox settings stay with you ([ADR 0007](../adr/0007-set-a-project-up-from-the-installed-plugins.md)). `claude-hooks init` creates them and `/guards:setup-project` fills them.

Already run the template's own copy of these files? See [Move to the plugins](move-to-the-plugins.md) instead.

## 1. Install the plugins

Install lines, project scope, updates and pinning: [README, "Updates and pinning"](../../README.md). Nothing is repeated here.

Creates: `.claude/settings.json` entries (`extraKnownMarketplaces`, `enabledPlugins`), written by `claude plugin install --scope project`.

`lead-board`, from the same marketplace, is optional: the PR board and inbox delivery of a [lead session](run-a-lead-and-workers.md). It needs `guards` and its binary. It acts only in the lead, a session `claude-hooks lead` started or one where you typed `/guards:lead`, and there it runs `.claude/bin/claude-hooks` outside the sandbox.

### Pin the marketplace to a plugin tag

A plugin release is a tag `<plugin>--vX.Y.Z` on the commit of `main` that raised that plugin's version ([ADR 0004](../adr/0004-a-project-is-a-layer-and-releases-are-tagged.md)). The repository's Tags page lists them, newest first. A pin is on the marketplace, so one tag fixes every plugin at that commit: the newest tag holds every release before it.

To pin, add the marketplace at the tag before the first install:

```bash
claude plugin marketplace add AlexisBalayre/claude-code-config#guards--v1.6.0
claude plugin marketplace list --json
```

The second command must show the tag as that marketplace's `ref`. A marketplace you already added keeps its ref: run `claude plugin marketplace remove claude-code-config`, undo what that changed in `.claude/settings.json`, then add it at the tag and install the plugins again. Commit the `ref` under `extraKnownMarketplaces`, so that every clone takes the same release:

```json
"claude-code-config": {
  "source": { "source": "github", "repo": "AlexisBalayre/claude-code-config", "ref": "guards--v1.6.0" }
}
```

## 2. Set the project up

Start Claude Code at the root of your main checkout and run `/guards:setup-project`.

1. Until `.claude/bin/claude-hooks` is there, the hooks that block (git, push, frozen and generated paths, file names) refuse every call, so the skill first prints `sh <plugin dir>/scripts/claude-hooks-setup`. Run it in a plain terminal, from the git root. It downloads the release named in the plugin's `PIN` to `.claude/bin/claude-hooks` and writes the git `pre-commit` and `pre-push` hooks, leaving any hook that is not its own alone. See the [`guards` README](../../plugins/guards/README.md) for what the git hooks pin and for a `core.hooksPath` outside the git directory.
2. Run the skill again. It works on a branch, runs [`claude-hooks init`](../../plugins/guards/docs/commands/init.md), surveys the code and asks what the code cannot answer. It fills `.claude/project.env`, `AGENTS.md` and `docs/conventions/`, then writes `.claude/settings.json`, which you accept in Claude Code's permission prompt. It prints the `lead` and `workers` shell functions, for you to paste, and the `claudeMdExcludes` line, which the skill writes to `.claude/settings.local.json` if you ask it for that file.
3. Run the setup command again, since the git hooks pin the `LINT_CMD`, `INSTALL_CMD`, `DEPS_LOCKFILES` and `DEPS_DIRS` lines of `project.env` and refuse to run once those change. Commit and open a PR.

A rerun keeps what you wrote. Rerun the setup command after the pin moves and whenever one of those four lines changes.

The `pre-push` hook does not run `claude-hooks verify`: it only looks for a stamp of a green verify on the pushed tree, and refuses the push without one. So every push is: commit, run `.claude/bin/claude-hooks verify`, then `git push`, in your own terminal or in a session that may write the git directory.

## 3. What the settings protect

`guards` runs the project's `.claude/bin/claude-hooks` from the hooks it ships, and the commands in `.claude/project.env`, outside the sandbox. Whoever can write those files controls what runs, so deny writes to them twice: with a sandbox deny, for the commands a session runs, and with an `Edit` deny, since the Edit and Write tools ignore the sandbox. Also deny the git directory, which holds the git hooks and the copy of the binary that each hook runs. `Edit(/.git)` covers the path itself and `Edit(/.git/**)` what is inside it. These denies cover a session started in the main checkout. They do not cover linked worktrees (`.worktrees/<name>`, with their `.git` files), and for a session started in a linked worktree they do not cover the shared git directory, which holds the git hooks and the binary copy. What a session writes there can run with your rights. A project that runs sandboxed sessions in or next to linked worktrees sets those paths in managed settings (their location depends on the OS) or accepts that risk. The paths there are absolute: in `permissions.deny` an absolute path takes two leading slashes (`Edit(//<abs>)` and `Edit(//<abs>/**)`), and in `sandbox.filesystem.denyWrite` it is plain `<abs>`. Take the shared git directory from `git rev-parse --path-format=absolute --git-common-dir`; the `.worktrees` folder sits in the main checkout, the parent of that directory. The `denyWrite` entries hold only while the sandbox is on and cannot be bypassed: `failIfUnavailable` makes a sandbox that cannot start stop the session instead of running unsandboxed, `allowUnsandboxedCommands` set to `false` stops a session retrying a command outside it, and a command in `sandbox.excludedCommands` (from any settings file) runs outside it, so leave `git` and your package manager off that list. These denies narrow the risk and do not close it. The hooks run content of the checkout outside the sandbox: the config files of your lint and format commands (`eslint.config.js` is JavaScript that ESLint runs, and `package.json` and other tool configs work the same way) and the tools those commands resolve (`npx` prefers `node_modules/.bin/eslint`). A longer deny list does not cover them, since your sessions must be able to edit your own source and config. What a session writes there runs unsandboxed at the end of the turn that wrote it: the `Stop` hook runs `FORMAT_FIX_CMD` and `LINT_CMD` on the changed source files before you can review them. So do not treat the sandbox as a boundary for what these hooks execute. If you do not trust a session, leave both commands empty for it. Because the denied git directory blocks commits from a sandboxed session in the main checkout, commit, verify and push from your own terminal, and read the diff first: the commit hooks and `verify` then run your commands on what the session wrote, with your own rights.

`init` prints the `Edit` denies, and with `--sandbox` the sandbox block, and the skill or you write them to `.claude/settings.json`. Without it, the `Edit(/.git)` denies still feed the sandbox's write denies, so where the sandbox is on for another reason a sandboxed commit can fail. `--sandbox` in a repository whose sessions commit from the main checkout stops them: the [`init` page](../../plugins/guards/docs/commands/init.md) says more.

Install `guards` at project scope only, and keep the binary out of git (`init` adds `.claude/bin/` to `.gitignore`). Trust notes: the [`guards` README](../../plugins/guards/README.md).

## 4. The CI review

Call the workflow from yours, with no file of `tools/` or `plugins/` in your repository: [Use the CI review from another repository](use-the-ci-review.md). A rule every CI reviewer must read, whatever files a change touches, such as your security controls, goes in `.claude/review-manifest.md`: CI reads it from the default branch.

## 5. What stays in your project

No plugin installs these, and no plugin update changes them:

- `.claude/settings.json`: permissions, the sandbox, `env`, `statusLine`, the marketplaces and `enabledPlugins`.
- `.claude/project.env`: your commands, paths and trunk.
- `AGENTS.md`, `CLAUDE.md`, `docs/conventions/` and its links in `.claude/rules/`.
- Workflows and git hooks.
- Your own skills, agents and hooks, and `.claude/review-manifest.md`, `.claude/spot-checks.tsv` and `.claude/worker/` when you have them.

The reviewers and the convention checks take no rule from the plugin: to change what one enforces, write it in a convention doc. A doc reaches a session only when it lists `paths:`, `.claude/rules/<area>-conventions.md` links to exactly `../../docs/conventions/<area>.md`, and `CLAUDE.md` imports `AGENTS.md`. A project agent file does not override a plugin agent: the plugin's skill dispatches it by its namespaced name, such as `review:review-security`.

Why each is there: [The `.claude/` directory](../explanation/claude-directory.md).
