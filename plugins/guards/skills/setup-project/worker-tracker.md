# The worker's tracker keys

Take the tool names and argument keys from the tracker server's tool list, never from memory. A tracker with ids such as `T-123` and tools `get_issue(id, fields)` and `update_issue(id, body)` on a server named `tracker`, in `.claude/project.env`:

```sh
TRACKER_ID_PATTERN='T-[0-9]+'
WORKER_TRACKER_TOOL="mcp__tracker__update_issue"
WORKER_TRACKER_ID_PREFIX="T-"
WORKER_TRACKER_OWN_KEYS="id body"
WORKER_TRACKER_READ_TOOLS="mcp__tracker__get_issue"
WORKER_TRACKER_READ_KEYS="fields"
```

Record the pattern with the tool, as [tracker.md](tracker.md) says: a pattern alone lets a tool of any server in `WORKER_MCP_CONFIG` write the ticket with the listed keys, and a tool alone leaves the skills on GitHub. Worker `<handle>-123` then owns ticket `T-123`. List no write key the user would not let a worker set unasked (a status, an assignee), and no read key that names another ticket or a project. The lead can name the worker's line in the `w` tree with `worker-launch --queue <handle>-123 --title '<title>'`: delete every `'` from the title first, since a ticket's text is untrusted and a `'` ends the shell quoting.
