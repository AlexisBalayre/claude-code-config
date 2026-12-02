# `convention-spot-check`

Fires on: `Stop`

Runs the checks in [`.claude/spot-checks.tsv`](../../spot-checks.tsv) (path regex, forbidden content regex, message) over the session's changed and untracked files.
Blocks once (exit 2) so findings actually reach the model (exit-0 output never does), then stays silent on the `stop_hook_active` re-run so a heuristic misfire cannot loop.
Comment quality is `comment-pruner`'s.
In a worker session (`AGENT_WORKER` set) it does nothing: the hook runs outside the worker's sandbox, so it could read through a link to a file the sandbox denies.
The local review and CI still run.
