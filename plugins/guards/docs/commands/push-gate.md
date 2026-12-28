# `push-gate`

Fires on: `PreToolUse(Bash)`

Asks the user before a push that can create a branch on `origin`, unless the branch is listed in `$AGENT_APPROVED_PLANS`, and before a `gh` call that can merge.
The lead's `merge-poll` drops a merged PR's line and `worktree-remove` a deleted branch's, each from the state directory's `approved-plans` and from another file `$AGENT_APPROVED_PLANS` names.
Only a plain `git push origin <branch>`, alone in its call, can skip the prompt.

With `GITHUB_APP_ID` set, outside a worker, a `gh` call that writes an issue, a PR or a comment under the user's login is denied, naming [`post`](post.md): `issue create`, `comment`, `edit`, `close` and `reopen`; `pr create`, `edit`, `review`, `close`, `reopen` and `comment` (but a lone `@claude review` or `@claude review full`; any other review request is yours to post); and the `gh api` writes of the same, REST or GraphQL.
`pr ready` and resolving a thread stay under the user's login.
The deny reads command text, then again without heredoc bodies and comments, with what each `$(...)` runs read as commands of its own, the `$(...)` itself as an expansion, and each `$'…'` as one word. It guards a habit, not a lead set on writing: a `$(...)` in a heredoc body is only asked, and the `)` of a `case` pattern inside `$(...)` ends it early, so a write there may only be asked, as may one in backticks or a function body.

Text that spells `gh` asks too, unless each `gh` has a listed shape or the call only reads, stages or commits.
Such a call holds only known reads, `git add` of plain paths and `git commit` with no pathspec, a message source and no option but `-a`/`--all`, `-q`/`--quiet`, `-s`/`--signoff`, `--amend`, `--no-edit`, `-m`/`--message` and `-F`/`--file`.
Such a call may also hold one `cd`, to a target that starts with `/` or `./`, holds no `..` and is a directory inside the project `CLAUDE_PROJECT_DIR` names. It then names no file outside that project, seen from the starting directory or the entered one, no path under `/proc` or `/dev` and no directory for `diff`, and holds no git command, which would run under the config of that directory's repository.
A heredoc, a redirect other than `2>/dev/null` and `2>&1`, or an expansion keeps the prompt.
A git hook or editor that an earlier call set up can still run a commit message as a command, as it can the file that `git commit -F` reads.

`push-gate` also asks in these cases:

- `<branch>` is not the local branch `refs/heads/<branch>`: a symbolic ref, a tag or `heads/<name>`, which git pushes to another ref.
- A `gh api` call writes a ref or a file (`git/refs`, `contents`, `update-branch`, a branch `rename`, or a GraphQL ref mutation).
  A read of the same paths passes.
- `push.followTags`, `push.recurseSubmodules` (other than `check`) or `submodule.recurse` is on, in any config file git reads: the push then carries tags or submodule commits no plan covers.
- `AGENT_GH_REPO` is set, as in a launched session, and origin's push URL is not that repository's: the plans and `PUSH_GATE_REMOTES` then approve nothing.
- Origin's push URL is not one `PUSH_GATE_REMOTES` lists.
  The gate looks a branch up on origin from outside the sandbox, at a URL the agent can set, so it reaches only the URLs that variable names in the `env` of `settings.json`.
  Entries are separated by spaces; each is a whole URL, a prefix ending in `/` (`https://github.com/`), or an scp-form prefix ending in `:` (`git@github.com:`; a `:` prefix that holds `://` matches nothing), followed only by letters, digits, `.`, `_`, `/` and `-`, spelt as `git remote get-url --push origin` prints it.
  Without the variable, every push of a branch the plans do not list asks.
