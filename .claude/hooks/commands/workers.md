# `workers`

Event: run by the user

Attaches to the tmux session `workers` on the socket `tmux.sock` of the state directory, or switches the client when run inside that server.
With no such session, it exits 2 inside a Claude session (`CLAUDECODE=1`), whose environment the server would hand to every worker; elsewhere it first creates one in the main checkout, fills `workers.tmux.conf` into `launch/` as `worker-launch` does and loads it over the user's own tmux config; when that fails, it warns and attaches all the same.
Whenever the session lacks a window named `watch`, or its watch has stopped beating (`board` prints `WATCH down`), it replaces that window with a detached one running [`watch`](watch.md) in the main checkout with `AGENT_WORK` and the resolved `WATCH_SECS` set, so running `workers` again restarts a watch that died or hung; a failed `new-window` only warns.
It finds the main checkout and the state directory, and refuses, as `lead` does.
