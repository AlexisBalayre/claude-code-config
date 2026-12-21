# `rule-audit`

Fires on: none (run by hand)

`claude-hooks rule-audit [--dir <transcripts>]` counts, from this machine's Claude Code transcripts, how often sessions broke or tried to break a rule.
It reads the main checkout's transcripts and its worktrees', or every `*.jsonl` under `--dir`, and sends nothing anywhere.

Each `Bash(...)` entry of the `deny` and `ask` lists in `.claude/settings.json` is a rule, so a merge through `gh pr merge` is counted by its `ask` entry.
A settings rule with no attempt has no row.
The built-in rows always print and cover what those lists cannot express: `--no-verify`, `rebase after a push`, `bare git stash`, `forced worktree remove`, `merge through gh api` and `frozen-path edit`.
A bare stash is one saved without a message, any `pop`, or an `apply` that names no entry.
A rebase, or a pull that rebases, counts when the same session had pushed from the same directory; `--continue`, `--abort`, `--skip` and `--quit` do not count.
A push counts when its call held no other command and succeeded, or its output shows a ref it updated under git's `To <url>` line.
In a call with several pushes, one such ref counts each of them.
The `retry after a refusal, to review` row lists a reworded call that followed a refused one: read the session before you call it a break.

Each row holds the rule, the attempts, how many were refused and the session ids.
A call counts as refused when Claude Code marks it denied, a hook blocks it, or its error starts with the reason of one of this repository's JSON denials.
It prints no command, path or message from a transcript.
An attempt under an `ask` rule counts even when you approved it.
Claude Code deletes transcripts after `cleanupPeriodDays` (30 by default).
