# The issue tracker

`TRACKER_ID_PATTERN` in `.claude/project.env` empty means GitHub Issues: write nothing for it. A project that goes back to GitHub has the pattern and `WORKER_TRACKER_TOOL` emptied and `docs/agents/issue-tracker.md` rewritten, each after the user's yes. Pull requests stay on GitHub.

For any other tracker, in this order:

1. `docs/agents/issue-tracker.md`: how to search, read, create, edit and comment on a ticket, with the exact tools or commands (from the server's tool list or the CLI's help, never from memory), the id format with a real example, and who closes a ticket after a merge. Show an existing file with your change, and write it only on a yes.
2. `TRACKER_ID_PATTERN`: a regex that the whole id matches, in single quotes, such as `'(ENG|OPS)-[0-9]+'`. Add the line when `project.env` has none. Write it after the tracker file: the skills stop on a pattern with no file.
3. Tell the user that a worker takes only an id that is a number or `<key>-<number>`, such as `12` or `ENG-12`. Another shape still works in the skills and `ready-check`.
4. Only for a tracker reached by an MCP server (`WORKER_MCP_CONFIG`), when the user wants a worker to read and update its own ticket with no grant: follow [worker-tracker.md](worker-tracker.md).

Then check the pattern from the git root. Write a file outside the checkout with the headings `## Goal`, `## What changed`, `## Done` and `## Merge danger`, then the line `Closes <example id>`, a blank line, and `Proof: check: setup`. Run `.claude/bin/claude-hooks ready-check --body-file <file>`. It passes when the output has a `PASS body` line.
