# `verify-queue add <head>... | drop <head> | list | run`

Event: run by the lead

Queues worker heads for `verify <commit id>` and runs up to `GATE_SLOTS` of them at once.
The queue is the folder `verify-queue/queue` in the state directory, with one empty file a head named by its full 40-character id, outside `handoffs/` so no worker writes it (`worker-launch` denies it as it does the other lead-only entries). `add`, `drop` and the runner each touch only their own head's file, so none can undo another's change. It refuses in a worker session and outside the main checkout, as `verify <commit id>` does.

- `add` queues each id that is not queued yet; one id that is not 40 hex characters queues none.
- `drop` removes an id; an id not queued is no error.
- `list` prints the queued ids, oldest first, a running one included, since a head leaves the queue when its verdict is printed.
- `run` starts `verify <id>` for queued heads, each in its own process group, never more than `GATE_SLOTS` at once (1 when empty; any other bad value exits 2). It reads the queue every 200 ms, so a head added during the run is started too, and so is a head added again after its verdict. For each finished head it prints `<sha7>: <the verify verdict line>`, the first `verify: ` line of its output, and takes it out of the queue; the log stays where `verify` puts it. It also appends `VERIFY <sha7> green|red <verdict line>` to `lead-inbox.txt` in the state directory, so a lead not reading the run's output still gets it; a head dropped writes none, and a failed append warns. A head that cannot be started prints `<sha7>: verify: red: could not start` and leaves the queue. It exits 0 when every head was green, 1 when one was red or could not start, and 130 after SIGINT, SIGTERM or SIGHUP, which stop the running verifies first.

With a `project.env` it cannot read, `run` exits 2 and names the file; `add`, `drop` and `list` do not read it.

A head dropped while its verify runs has that verify's process group sent SIGTERM, and its result is not printed.
A second `run` exits 2 with `a run is already going (pid <n>)`: the runner holds an exclusive `flock` on `verify-queue/runner.lock` and writes its pid there. The kernel drops the lock when the runner ends, SIGKILL included, so no lock is ever stale and the file is left in place.
