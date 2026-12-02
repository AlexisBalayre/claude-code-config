# `gate-lock <cmd> [args...]`

Event: run around a heavy command

Runs the command once it holds a slot of the repository's lock, in `.git`, and exits with its status. `GATE_SLOTS` in the main checkout's `project.env` sets how many commands hold a slot at once, from 1 (the default, also when empty) to 64; any other value exits 2. Waiters take slots in arrival order, and each prints, once a minute, the longest-held slot's holder and its own place in the queue. A slot whose holder died is cleared by the head of the queue. A call nested under a held slot runs at once. The slot count is read when a call starts, so after lowering it, calls already waiting keep the old count.
