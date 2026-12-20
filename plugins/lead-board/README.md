# lead-board

A mod for the lead session: `/board` shows `claude-hooks board` in a pane, a poll every 5 minutes toasts once when a PR turns ready and keeps the ready PRs in the status line, and every minute the unread `lead-inbox.txt` lines are delivered to the session. [`lead`](../guards/docs/commands/lead.md) describes each.

`claude-hooks lead` loads it from this folder with `--plugin-dir`; `template-sync` keeps the folder at this path in a project that took it, and the lookup falls back to `vendor/claude-code-config/plugins/lead-board` where the root has none. It is not listed in the marketplace: a session that loads it takes the lead's inbox lines, so no other session should.

It runs the project's `.claude/bin/claude-hooks` outside the sandbox.
