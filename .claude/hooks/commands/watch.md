# `watch [--once]`

Event: run in the `watch` window of the `workers` tmux session, started by [`workers`](workers.md)

The lead's watch, outside any Claude session, so it has no 30-minute limit and needs no re-arming. Each cycle, every `WATCH_SECS` seconds (60 when unset or not a positive number), it runs `merge-poll` and `board --changes` in the main checkout, as the lead would, and appends each line `board --changes` prints to `lead-inbox.txt` in the state directory (`merge-poll` appends its own `MERGED` lines). A cycle with nothing new appends nothing. `verify-queue run` appends its own `VERIFY` lines.
It writes nothing else but `watch.beat` (the time of the last cycle in which both commands succeeded, which [`board`](board.md) reads to print `WATCH down`) and its lock, and it merges, pushes and messages nothing. A command that fails prints its error to the window, writes no beat, and the watch goes on; the next cycle retries, and a watch that fails every cycle shows as down.
It holds an exclusive `flock` on `watch.lock` in the state directory for its whole run, so a second one exits 0 at once; the kernel drops the lock when it ends. `--once` runs one cycle and exits, without the lock.
It exits 2 on an argument it does not know, outside the repository, or with no state directory.
