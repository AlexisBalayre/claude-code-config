# `launch-tick`

Event: run by the lead

Starts the launches queued in `launch/queue.txt` in the state directory, oldest first, while fewer than `WORKER_CAP` workers run (all of them when the key is empty), each as a `worker-launch` of its own, with the tick's `AGENT_LEAD`, so every check of a direct launch runs again.
A line is removed once its launch succeeds.
A line whose worker already has a window open is dropped first, even at the cap.
A line whose issue has no worktree left is dropped, and no tick creates one.
A launch that fails stays queued, and the tick goes on to the next.
It exits 1 when it dropped a line or kept one whose launch failed; else 0, with nothing queued, at the cap, or once every line it tried has started; and 2 on an argument, a bad `WORKER_CAP`, a queue line it cannot read, a queue it cannot rewrite, no state directory, or, with a line queued, no `workers` session.
It takes the same lock as every launch, exits 2 when it cannot or the lock is still held after 30 s, and sets `AGENT_LAUNCH_TICKED` on each launch it starts, which then takes no lock and leaves the line to the tick.
