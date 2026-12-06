# `watch [--once]`

Event: run in the `watch` window of the `workers` tmux session, started by [`workers`](workers.md)

The lead's watch, outside any Claude session, so it has no 30-minute limit and needs no re-arming. Each cycle, every `WATCH_SECS` seconds (that of the main checkout's `project.env`, else of the environment; 60 when unset or not a positive number; [`workers`](workers.md) hands the window the value it resolved), it runs `merge-poll` and `board --changes --append` in the main checkout, as the lead would: the first appends `MERGED` lines to `lead-inbox.txt` in the state directory, the second appends the new PR actions there before it moves its record, so the watch appends nothing itself. A cycle with nothing new appends nothing. `verify-queue run` appends its own `VERIFY` lines.
It writes nothing else but `watch.beat` (the time of the last cycle in which both commands succeeded, which [`board`](board.md) reads to print `WATCH down`) and its lock, and it merges, pushes and messages nothing. A command that fails prints its error to the window, writes no beat, and the watch goes on; the next cycle retries, and a watch that fails every cycle shows as down.
It holds an exclusive `flock` on `watch.lock` in the state directory for its whole run, so a second one exits 0 at once; the kernel drops the lock when it ends. `--once` runs one cycle and exits, without the lock.
It exits 2 on an argument it does not know, outside the repository, or with no state directory.
