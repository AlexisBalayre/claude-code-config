# `lead [--continue] [claude args...]`

Event: run by the user

Replaces itself with `claude` in the main checkout.
With `--continue` or `-c` first, `claude --continue` and the other arguments, which resumes that checkout's last session.
It first exits 2, running nothing, when a plugin named `lead-board` sits in `dev-mods/<session id>/<folder>/` under `CLAUDE_CONFIG_DIR` (else `~/.claude`), and names each such folder: delete it, or start a new lead with plain `lead`.
Otherwise a new session named `lead-<main checkout folder name>` (each character other than letters, digits, `.`, `_` and `-` becomes `-`; plain `lead` when the folder name is empty), so checkouts with different folder names do not share a name that workers address by `AGENT_LEAD`; it prints `AGENT_LEAD=<name>` to stderr first. With `--continue` it passes no name and prints that the resumed session keeps its own. Its first prompt is `/lead`, or, when `lead-handoff.md` in the state directory is not empty, `/lead` asked to read it and continue; the extra arguments follow the prompt.
A new lead runs on `LEAD_MODEL` (default `sonnet`) advised by `LEAD_ADVISOR` (default `fable`; `off`, or the lead's own model, for none), with `--autocompact` set to `LEAD_AUTOCOMPACT` (default `200000`), all read from the main checkout's `.claude/project.env`. Extra arguments that pass `--model` drop both model keys, and one that passes `--advisor` or `--autocompact` drops that key. `--continue` passes none of them.
Either way, when the main checkout holds the `lead-board` mod (`.claude/mods/lead-board`), it first passes that folder as `--plugin-dir`, which no worker launch does.
The mod adds `/board`, which shows `claude-hooks board` in a pane; a poll every 5 minutes, which toasts once when a PR's ready check turns PASS and keeps the ready PRs in the status line; and the delivery, every minute, of unread `lead-inbox.txt` lines to its own session, as one prompt under the mod's name (no read starts while the last one or its prompt still waits, and a held line that comes again is sent once; lines that do not enter are each toasted once, then held and submitted again every minute until they do; a failed read toasts once and holds the status at `inbox: failed` until a read succeeds), with a note in the system prompt saying it delivers them.
It runs `claude-hooks` from the session's project root, wherever a shell `cd` has gone.
The main checkout is the one above the current directory, found by path, so a worktree's git files do not choose it: from outside it and its `.worktrees/`, or where git there could read another repository (`.git/commondir`, `extensions.worktreeConfig`, a directory inside `.git` or reached by a link out of `.worktrees/`), it exits 2.
The state directory is `AGENT_WORK`, else `~/.agent-work/<main checkout name>`.
`setup.sh`, run in the main checkout, prints `lead` and `workers` shell functions that run that checkout's binary from any repository.
