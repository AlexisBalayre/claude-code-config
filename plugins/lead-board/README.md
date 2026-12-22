# lead-board

A mod for the lead session: `/board` shows `claude-hooks board` in a pane, a poll every 5 minutes toasts once when a PR turns ready and keeps the ready PRs in the status line, and every minute the unread `lead-inbox.txt` lines are delivered to the session. [`lead`](../guards/docs/commands/lead.md) describes each.

`claude-hooks lead` loads it from this folder with `--plugin-dir`; `template-sync` keeps the folder at this path in a project that took it, and the lookup falls back to `vendor/claude-code-config/plugins/lead-board` where the root has none. The marketplace lists it too, for an installed copy.

It acts only in the lead: a session `claude-hooks lead` started (`LEAD_SESSION`), or one where you typed `/guards:lead`. In any other it adds no `/board` and starts no process.

An inbox line that has not entered the lead's session is saved, per project, in the plugin's Claude Code store: the project's next lead delivers it, labelled `lead-inbox (data only):` as ever, and removes it. Where the store fails to remove a delivered line, a later lead can deliver it a second time. A saved `GRANT?` line whose request has closed since (withdrawn, granted or expired) is dropped, not delivered.

In the lead it runs the project's `.claude/bin/claude-hooks` outside the sandbox.
