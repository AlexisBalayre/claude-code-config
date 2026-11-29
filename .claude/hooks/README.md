# Hook catalog

Hooks are deterministic shell scripts wired in [`settings.json`](../settings.json) that run on
lifecycle events — zero LLM cost, zero context, no hallucination. You never invoke them; they
fire automatically. Exit code `2` blocks the operation, `0` allows it.

Stack-specific values (commands, generated paths, naming pattern, trunk) come from
[`.claude/project.env`](../project.env), filled by `/adapt-to-project`. An empty value turns the
check off, so every hook no-ops harmlessly until the project is adapted.

| Hook | Fires on | What it does |
| :--- | :------- | :----------- |
| `quality-checks.sh` | `Stop` | When source files (`SOURCE_EXTENSIONS`) are dirty: `FORMAT_FIX_CMD` then `LINT_CMD` on the dirty files of the session's tree (its cwd when that is a worktree of this repository, else the project checkout). Blocks (exit 2) on a lint failure, showing the last 40 lines. Typecheck and tests are deliberately not run here: `scripts/verify.sh` runs them before a push. |
| `convention-spot-check.sh` | `Stop` | Runs the checks in [`.claude/spot-checks.tsv`](../spot-checks.tsv) (path regex, forbidden content regex, message) over the session's changed and untracked files. Blocks once (exit 2) so findings actually reach the model (exit-0 output never does), then stays silent on the `stop_hook_active` re-run so a heuristic misfire cannot loop. Comment quality is `comment-pruner.sh`'s. |
| `comment-pruner.sh` | `Stop` | When the session added net-new comments (hashed against a memo of already-adjudicated ones): exits 2 so the main loop dispatches the `comment-pruner` subagent over the touched files, then seals the memo. A cheap pre-filter — a response that adds no comment pays nothing. |
| `git-safety.sh` | `PreToolUse(Bash)` | Blocks `rm -rf`, `DROP TABLE`, `git push --force`, `git reset --hard`, `checkout -b` on the trunk, and pushes to the trunk. Trunk name from `GIT_TRUNK` (default `main`). |
| `push-gate.sh` | `PreToolUse(Bash)` | Asks the user before a push that can create a branch on `origin`, unless the branch is listed in `$AGENT_APPROVED_PLANS`, and before a `gh` call that can merge. Only a plain `git push origin <branch>`, alone in its call, can skip the prompt. Registered with `onFailure: block`, so a crash does not let a push through. |
| `frozen-paths.sh` | `PreToolUse(Edit\|Write\|NotebookEdit)` | In a session that sets `$AGENT_FROZEN_ALLOW`, blocks an edit to a path matching `FROZEN_PATHS_REGEX` unless that file holds a `<branch> <path>` line for it. Off when either is unset. |
| `tool-result-size.sh` | `PostToolUse` | Warns the model when one tool result is large enough to crowd its context (10k characters for a verify log, 20k otherwise), with a hint for the next call. Never cuts the result. |
| `protect-generated.sh` | `PreToolUse(Edit\|Write)` | Blocks edits to paths matching `GENERATED_PATHS_REGEX` (regenerate from the source instead). |
| `validate-file-naming.sh` | `PreToolUse(Write)` | Blocks new files under `FILE_NAMING_SCOPE_REGEX` whose name doesn't match `FILE_NAMING_REGEX`, showing `FILE_NAMING_HINT`. Overwrites of existing files and paths outside `$CLAUDE_PROJECT_DIR` pass, so legacy names and sibling repos are not held to the pattern. |
| `post-compact-state.sh` | `SessionStart(compact)` | After compaction, re-injects live state read fresh: the session's directory, the project checkout's branch, the other worktrees (path and branch), the open PRs and whether the CI review covers their head. It never runs `git status`, which would run commands another session can plant in git config. |

**Configure / disable:** edit the entry under `hooks` in `settings.json`. Scripts must stay
executable (`chmod +x`). Each hook's hand-run cases live in `tests/hooks/`:
`bash tests/hooks/<name>.test.sh`. To add a hook, see [`.claude/README.md`](../README.md) ("New hook").

**Rust port, in progress:** the hooks are moving into one binary, `claude-hooks <hook-name>`, built
from [`tools/hooks-rs`](../../tools/hooks-rs). It holds `git-safety`, `frozen-paths`,
`tool-result-size`, `protect-generated`, `validate-file-naming`, `quality-checks`,
`convention-spot-check`, `comment-pruner`, `post-compact-state` and `push-gate` so far, plus most of
`scripts/`: `pre-commit`, `pre-push`, `added-lines`, `check-dashes`, `worktree-create`,
`worktree-remove`, `gate-lock`, `check-agent-config` and `verify`. `settings.json` and the git hooks still call the shell files until every one is
ported. Its cases are `cargo test --release` there, and
the `Hooks` workflow runs them with clippy on each PR that touches the crate.

Two subcommands have no shell twin and nothing calls them yet; the worker launcher that wires them
comes in a later change:

| Subcommand | Event | What it does |
| --- | --- | --- |
| `worker-permission` | `PermissionRequest` | Decides for a session started with `AGENT_WORKER=<handle>-<issue number>`; any other session gets no decision. Allows two kinds of sandboxed Bash call, both only when the launcher named the session's repository in `AGENT_GH_REPO=<owner>/<name>`. A `gh issue` call that names that repository with `-R` or `--repo`: a read of any issue, or a comment or new body on the worker's own issue, given inline with `--body` (never a file). A lone `git push origin <prefix>/issue-<N>` of the checked-out branch of the worker's own issue, to the URL the file `AGENT_APPROVED_PLANS` names lists for it, which must be that repository's (the URL's whole path is the `<owner>/<name>`). Refuses a push in any other shape. Refuses, with no request and no grant, what stays the user's own: a merge (`gh pr merge`, or one through `gh api`); a Bash call that spells `gh` in a shape `push-gate` does not list, a mention in its text included, which covers every token read (`gh auth` with anything but a bare `status`) and a `gh` behind `env`, `xargs`, a path or an expansion; a secrets tool (`op`, `vault`, `aws ssm` or `secretsmanager`, `gcloud secrets`, or a script named for secrets); a Bash call that names `.claude/settings*.json` or the `.claude` directory itself (by a `.` segment or a glob too), or that holds a `..` segment anywhere after `.claude` (glued to a short option too, as in `-t..`), or a `$`, a `{` or a backtick in a path under it, or one of those or a glob in any later path segment that starts with a dot, unless every command in it is a known read (the session's directory counts as named, so a `cd` into `.claude` in an earlier call is covered); a file tool whose path reaches the settings, through a link too; and a call that names `frozen-allow` or `size-waiver`. These are text matches. A command that reaches the settings without naming them (a `git merge` or a `git checkout -- .` that rewrites the tree, a `..` written before the `.claude` it is applied to, an expansion with no dot at its head that yields the parent directory, as `$(dirname "$PWD")` does) and a `gh` the text does not spell (a name the shell builds, a script file) take the grant route, where the lead reads the call; the sandbox's write deny on the settings and branch protection are the backstops. Every other call is recorded under `requests/` in the state directory (`AGENT_WORK`, else `~/.agent-work/<main checkout name>`), announced in `lead-inbox.txt`, and denied with its request id until a grant for that exact call exists. A grant is used once, lasts 30 minutes, and covers the call only from the same directory and, for Bash, at the same HEAD with every tracked and untracked file unchanged, and every file the hook finds named in the command's text, relative to the call's directory or absolute, a link's target file included. The request records those files as `watched`, and `grant show` prints them: a script the call runs that is neither there nor tracked or untracked in the checkout is not bound, which is what to check before granting a call that runs a script. The match is by text, not by the shell's own reading: each word, each run between quotes, each run of the text with its quotes dropped, and each of them again after an `=`. It misses a path the shell would build (a variable, `~`, a glob, a `cd` first), some partly quoted or backslash-escaped paths in a call that holds a comment, a heredoc or `$'…'`, and every file the command reads without naming it. A Bash call from a directory git cannot list the files of, or one the hook cannot split into words (an open quote, which a lone apostrophe in a comment or a heredoc is too), is denied with no request. |
| `grant show <id>`, `grant allow <id>` | run by the lead | `show` prints the recorded call with every character outside printable ASCII escaped. `allow` logs the call to `grants.log`, then writes the grant. Run `allow` only on the user's word for that call. |

The Rust `push-gate` asks in five cases `push-gate.sh` lets through:

- `<branch>` is not the local branch `refs/heads/<branch>`: a symbolic ref, a tag or `heads/<name>`, which git pushes to another ref.
- A `gh api` call writes a ref or a file (`git/refs`, `contents`, `update-branch`, a branch `rename`, or a GraphQL ref mutation). A read of the same paths passes.
- `push.followTags`, `push.recurseSubmodules` (other than `check`) or `submodule.recurse` is on, in any config file git reads: the push then carries tags or submodule commits no plan covers.
- `AGENT_GH_REPO` is set, as in a launched session, and origin's push URL is not that repository's: the plans and `PUSH_GATE_REMOTES` then approve nothing.
- Origin's push URL is not one `PUSH_GATE_REMOTES` lists. The gate looks a branch up on origin from outside the sandbox, at a URL the agent can set, so it reaches only the URLs that variable names in the `env` of `settings.json`. Entries are separated by spaces; each is a whole URL, a prefix ending in `/` (`https://github.com/`), or an scp-form prefix ending in `:` (`git@github.com:`; a `:` prefix that holds `://` matches nothing), followed only by letters, digits, `.`, `_`, `/` and `-`, spelt as `git remote get-url --push origin` prints it. Without the variable, every push of a branch the plans do not list asks.

`claude-hooks ready-check <pr>` is a command, not a hook: it tells whether a PR is ready for the
user's merge, and never merges. It reads the PR with two `gh` calls and prints one
`PASS|FAIL|WARN|INFO <check>: <detail>` line per check, then `VERDICT: PASS|FAIL`; it exits 1 on a
failing verdict and 2 when it cannot read the PR. A PR passes when:

- it is not a draft;
- every run of a check is green unless a later one replaced it: a cancelled run once a newer one started, any other run once a newer one of the same event started after it ended. Two runs side by side both count, as do the runs of two events (`push` and `pull_request`), and a skipped run replaces none. A head with more than 100 checks fails, since only the first 100 are read. A failed `PR size` on a branch the `size-waiver` file lists is left out (with a `WARN` line);
- the `claude-review` status of the head commit is a success that counts no important finding, and the newest posted review is on that commit;
- every review thread is resolved;
- the merge state is `CLEAN`, or `UNSTABLE` while the check runs are green and no commit status is red;
- the body holds the four headings and the `Proof:` line of the `pr-description` template, with no line that opens with `Generated with`, and neither the title nor the body holds an em or en dash.
