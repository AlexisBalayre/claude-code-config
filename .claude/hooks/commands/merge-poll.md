`claude-hooks merge-poll` is the lead's command too.
With one `gh pr list` call it reads up to 100 PRs merged into the trunk (`GIT_TRUNK`, default `main`), most recently updated first, and appends to `lead-inbox.txt` one `MERGED <pr> <branch> <sha>` line, `<sha>` the merge commit, for each whose branch starts with `<WORKTREE_BRANCH_PREFIX>/` (default `feature`), a fork's PR excepted.
It skips a PR for which a line of the inbox already starts with `MERGED <pr> `: the inbox is its only record, so a first run reports every such PR in that list, and a cut or replaced inbox has them reported again.
A PR with no merge commit listed yet waits for the next run, and more than 100 merged PRs updated between two runs leave some out.
Before the append, it drops each reported branch's line for origin's push URL from `approved-plans` in the state directory, the file workers are named, and from another one `AGENT_APPROVED_PLANS` names, so a later branch of that name starts with no approved plan; every other line stays, and a merge already reported drops nothing.
A merge first reported after a follow-up worker on the same branch name had its plan approved drops that approval too: the lead adds the line again, or the worker's push needs a grant.
It prints nothing on success, writes nothing else and runs no cleanup.
It takes no lock, so run one at a time.
It exits 2 on an argument, inside `.worktrees/`, on a `.git/commondir` or a worktree config as `board` refuses them, on a `gh` failure or a reply that is no JSON list, with no state directory and on an inbox it cannot read, all with nothing written; with the inbox unwritten, on an approved-plans file it cannot rewrite or, with a merge to report, on an origin with no push URL; and also when the write fails.
