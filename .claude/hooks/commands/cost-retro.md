# `cost-retro`

Fires on: none (run by hand)

`claude-hooks cost-retro [--dir <transcripts>] [--prices <file>]` prices, from this machine's Claude Code transcripts, what sessions cost per month and per PR.
It reads the main checkout's transcripts and its worktrees', or every `*.jsonl` under `--dir`, and sends nothing anywhere.

It prints two tables, by month (UTC) and by PR, each split by session and model.
The `all` row of a month or PR is its total.
A session is `subagent` for a subagent's requests, `lead` when `claude-hooks lead` named it, `worker` when it stood in a worktree, else `other`.
An entry belongs to the next PR its branch was linked to, else the last one; the trunk's entries, and those of a branch with no PR, stay under the branch name.
Cache reads have their own token and cost columns.
The `compactions` column counts the times a session compacted its context.

Prices come from `tools/hooks-rs/src/prices.tsv`, built into the binary, with the page and date they were read from; `--prices` reads another table of the same form.
A request to a model the table does not list shows its tokens and `unpriced`, and a total that holds one ends in `+unpriced`.
The figures are list prices for the Claude API, not a bill: a subscription charges differently.
Requests Claude Code writes to no transcript, and server tool fees such as web search, are not counted.
It prints no command, path or message from a transcript.
Claude Code deletes transcripts after `cleanupPeriodDays` (30 by default).
