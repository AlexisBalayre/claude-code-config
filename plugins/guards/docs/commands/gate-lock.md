# `gate-lock <cmd> [args...]`

Event: run around a heavy command

Runs the command once it holds a slot of the repository's lock, in `.git`, and exits with its status.
`GATE_SLOTS` in the main checkout's `project.env` sets how many commands hold a slot at once, from 1 (the default, also when empty) to 64; any other value exits 2.
A `project.env` it cannot read exits 2 as well; a command run inside `verify`'s sandbox takes no lock and reads none.
Waiters take slots in arrival order, and each prints, once a minute, the longest-held slot's holder and its own place in the queue.
A slot whose holder died is cleared by the head of the queue.
A call nested under a held slot runs at once.
So does a call in [`verify`'s sandbox](verify.md), where no slot can be taken: it does not queue.
The slot count is read when a call starts, so after lowering it, calls already waiting keep the old count.
A worker can write `.git`, so no link there is followed.
A link, or a path of another type than the lock makes (a directory for the queue and each slot, a plain file for a queue entry, `pid` and `label`), stops the call that reads it with exit 1 and a message naming it, as does a foreign file that keeps a stale slot from being cleared.
