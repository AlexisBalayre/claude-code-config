# `rule-audit`

Fires on: none (run by hand)

`claude-hooks rule-audit [--dir <transcripts>]` counts, from this machine's Claude Code transcripts, how often sessions broke or tried to break a rule.
It reads the main checkout's transcripts and its worktrees', or every `*.jsonl` under `--dir`, and sends nothing anywhere.

Each `Bash(...)` entry of the `deny` and `ask` lists in `.claude/settings.json` is a rule, so a merge through `gh pr merge` is counted by its `ask` entry.
The built-in rows cover what those lists cannot express: `--no-verify`, `rebase after a push`, `bare git stash`, `forced worktree remove`, `merge through gh api` and `frozen-path edit`.
The `retry after a refusal, to review` row lists a reworded call that followed a refused one: read the session before you call it a break.

Each row holds the rule, the attempts, how many were refused and the session ids.
It prints no command, path or message from a transcript.
An attempt under an `ask` rule counts even when you approved it.
Claude Code deletes transcripts after `cleanupPeriodDays` (30 by default).
