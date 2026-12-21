# lead-board

A mod for the lead session: `/board` shows `claude-hooks board` in a pane, a poll every 5 minutes toasts once when a PR turns ready and keeps the ready PRs in the status line, and every minute the unread `lead-inbox.txt` lines are delivered to the session. [`lead`](../guards/docs/commands/lead.md) describes each.

`claude-hooks lead` loads it from this folder with `--plugin-dir`; `template-sync` keeps the folder at this path in a project that took it, and the lookup falls back to `vendor/claude-code-config/plugins/lead-board` where the root has none. Only the session `claude-hooks lead` started (`LEAD_SESSION`) takes the inbox lines and runs the poll; another that loads it gets `/board` alone. It is not listed in the marketplace.

It runs the project's `.claude/bin/claude-hooks` outside the sandbox.
