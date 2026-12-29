# `thread`

`claude-hooks thread` is the lead's command for [the user's word on GitHub](../../skills/lead/GITHUB-APPROVALS.md). A comment counts only when its author is a login of `GITHUB_APPROVERS` (spaces or commas, any case, a leading `@` dropped), a user and not a bot, an owner, member or collaborator of the repository, the comment was never edited, and it is newer than the cutoff. Both `GITHUB_APPROVERS` and `GITHUB_APP_ID` are read from the main checkout's `project.env` alone, and with either empty no comment counts.

- `thread plan <issue> <file>` posts `<file>` on the issue as the App's bot and records the comment GitHub answers under `logs/threads/` in the state directory. It refuses a file under `handoffs/` or `.worktrees/`, which a worker can write, a text with a home path, an email or a token, one that mentions no listed login, and a ticket of another tracker.
- `thread poll`, which [`watch`](watch.md) runs, appends one `COMMENT <issue> <number> <comment-id>` line to `lead-inbox.txt` for each new comment that counts on a worker's issue or open PR, never its text. `@claude review` and `/approve <head>` are not reported. It puts the `needs-answer` label on a thread while the bot's newest comment mentioning a listed login is newer than that login's last comment that counts, and takes it off then; an answer given in the terminal leaves it on. Under another tracker it polls the PR alone.
- `thread read <issue> <number> <comment-id>` reads the comment from GitHub. It prints `APPROVED <plan id>` when the whole comment is `/approve-plan`, on the issue, newer than the recorded plan, which still matches its record. Anything else that counts prints as `REPLY by <login> on #<number>` with every line quoted.

The cutoff is written by the first poll with both settings set, together with the list of logins: a changed list waits for a new one, and each watch cycle with either setting empty deletes it. So no comment posted before the setting was on ever counts. A merged branch and a removed worktree's branch drop the plan record.

Each form refuses to run in a worker and exits 2 on an argument it does not take, on a refusal and on a `gh` failure.
