# `convention-spot-check`

Fires on: `Stop`

Runs the checks in the project's `.claude/spot-checks.tsv` over the session's changed and untracked files; with no such file it does nothing.
Each line is one check, three fields separated by tabs: a path regex, a regex of forbidden content and a message naming the conventions doc; a line that starts with `#` is a comment, and a check with a regex that does not parse is skipped.
For example, `^src/domain/`, `from ['"]\.\./infra`, `src/domain must not import infra (core.md §Structure)`.
Blocks once (exit 2) so findings actually reach the model (exit-0 output never does), then stays silent on the `stop_hook_active` re-run so a heuristic misfire cannot loop.
Comment quality is `comment-pruner`'s.
In a worker session (`AGENT_WORKER` set) it does nothing: the hook runs outside the worker's sandbox, so it could read through a link to a file the sandbox denies.
The local review and CI still run.
