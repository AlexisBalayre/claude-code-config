# `worker-tmux send <name> <text>`, `read <name>`, `stop <name>`, `list`, `jump <prefix>`, `menu [client]`, `next [client]`, `badge <window id>`

Event: run by the lead

Drives the window of the worker `<name>` (`<handle>-<issue number>`, never `lead`) in the tmux session `workers`, on the socket `tmux.sock` of the state directory, through the pane the launcher recorded in the window option `@worker_pane`, never the window's active pane. `send` pastes the text into the worker's prompt box as one bracketed paste and presses Enter. It sends nothing and exits 1 while the pane is in a tmux mode (copy mode swallows the Enter), or its last rows show a dialog or a prompt box that is not an empty one in normal mode: all three are the user's to answer. A dialog is an indented `❯ 1.` option or the words `Esc to cancel` outside the box, so a past message that holds those words keeps `send` refusing until it leaves the pane's last 15 rows. The hint Claude Code draws dim in an empty box is no text. After the paste it looks again, for two seconds at most, and presses Enter only once the box holds the pasted text and nothing else, or the `[Pasted text #1 +4 lines]` mark Claude Code folds a long paste into; otherwise it exits 1 with no Enter, and the text may be left in the box for the user to clear. Sends take turns under a lock on the state directory, so two at once never join in one box; a send that cannot take it within 10 s exits 1, naming the directory, with nothing sent. It exits 2 on a text the prompt box would read as a mode (a first character `/`, `!`, `#` or `&`), on a first character outside printable ASCII, and on any control character but a newline or a tab. `read` prints the pane's last 40 rows that are not blank, with control characters dropped. `stop` kills the window. `list`, `jump`, `menu`, `next` and `badge` cover the windows of `workers` whose recorded pane runs a live session of the window's name, read from `sessions/<pid>.json` under `$CLAUDE_CONFIG_DIR`, else `~/.claude`: a file whose pid is dead is skipped, and the newest of a name wins. A worker is `waiting` while its pane's last rows show a dialog, as `send` tells one; else `working` for the status `busy` or `shell`, `idle` for `idle`, and `?` for any other. `list` prints a row a worker: name, state, time since the session's status last changed, window index and working directory, with `~` for the home directory. `jump` selects the worker named `<prefix>`, else the one worker whose name starts with it, then attaches to `workers`, or switches the client when run inside that server; several matches or none exit 1 and list the rows. `menu` opens a tmux menu of the workers on the keys `1` to `9` and `a` to `z` without `j`, any further worker having none. `next` selects a waiting worker, else the one idle the longest (of several waiting, the one whose status is oldest), takes the current window only when no other is waiting or idle, and shows a message when none is waiting or idle. `badge` prints the state as a filled pill, black on its colour (red waiting, yellow idle, green working, grey `?`), nothing for a window with no worker, and keeps the window's line of the `w` tree, described below, in the window option `@worker_line`, which it unsets for such a window. A session's name and an issue's title reach tmux with every `#` doubled, and a status or a PR state only as one of the words listed here, so none can run a `#(...)` command.

The `w` key of the `workers` server opens tmux's window tree, which shows one line per worker
window: the name, the state, how long the worker has been idle or waiting, the issue's PR and its
state, and the issue title. tmux cannot hide a window's pane rows, so an expanded window's pane row
repeats its line. The status line's `worker-tmux badge` sets the line on the window every five
seconds from what it holds locally, so opening the tree calls neither tmux jobs nor GitHub. The PR
part is as old as the lead's last `board` run: after 10 minutes it shows its age, `(15m old)`, and
`PR ?` stands for no `board` run yet. The title is read once, by `worker-launch`, cut to 60
characters.

| The line shows | Colour |
| --- | --- |
| state `waiting` | red, `colour203` |
| state `idle` | yellow, `colour221` |
| state `working` | green, `colour114` |
| state `?` | grey, `colour244` |
| PR `CI failed` | red, `colour203` |
| PR `draft` | purple, `colour141` |
| PR `CI pending` | yellow, `colour221` |
| PR `<n> important` (the review's blocking findings) | orange, `colour208` |
| PR `ready` (every `ready-check` line passes) | green, `colour114` |
| PR `open` (anything else still failing) | white, `colour255` |
| PR `unknown` (GitHub could not be read), `PR ?` | tan, `colour180` |
| `no PR` | grey, `colour244` |

The PR words are tried in this order: `unknown`, `CI failed`, `draft`, `CI pending`,
`<n> important`, `ready`, `open`.
