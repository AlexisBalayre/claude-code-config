# `push-gate`

Fires on: `PreToolUse(Bash)`

Asks the user before a push that can create a branch on `origin`, unless the branch is listed in `$AGENT_APPROVED_PLANS`, and before a `gh` call that can merge.
The lead's `merge-poll` drops a merged PR's line and `worktree-remove` a deleted branch's, each from the state directory's `approved-plans` and from another file `$AGENT_APPROVED_PLANS` names.
Only a plain `git push origin <branch>`, alone in its call, can skip the prompt.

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
