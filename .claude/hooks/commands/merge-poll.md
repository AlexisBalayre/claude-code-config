`claude-hooks merge-poll` is the lead's command too.
With one `gh pr list` call it reads up to 100 PRs merged into the trunk (`GIT_TRUNK`, default `main`), most recently updated first, and appends to `lead-inbox.txt` one `MERGED <pr> <branch> <sha>` line, `<sha>` the merge commit, for each whose branch starts with `<WORKTREE_BRANCH_PREFIX>/` (default `feature`), a fork's PR excepted.
It skips a PR for which a line of the inbox already starts with `MERGED <pr> `: the inbox is its only record, so a first run reports every such PR in that list, and a cut or replaced inbox has them reported again.
A PR with no merge commit listed yet waits for the next run, and more than 100 merged PRs updated between two runs leave some out.
It prints nothing on success, writes nothing else and runs no cleanup.
It takes no lock, so run one at a time.
It exits 2 on an argument, inside `.worktrees/`, on a `.git/commondir` or a worktree config as `board` refuses them, on a `gh` failure or a reply that is no JSON list, with no state directory and on an inbox it cannot read, all with nothing written, and also when the write fails.
