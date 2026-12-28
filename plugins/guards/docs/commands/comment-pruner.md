# `comment-pruner`

Fires on: `Stop`

When the session added net-new comments (hashed against a memo of already-adjudicated ones): exits 2 so the main loop dispatches the `comment-pruner` subagent over the touched files, then seals the memo.
Run as the `guards` plugin's hook (`CLAUDE_PLUGIN_ROOT` set), it names the subagent `guards:comment-pruner`, the plugin agent's namespaced type.
A cheap pre-filter: a response that adds no comment pays nothing.
A `project.env` it cannot read exits 1 and says why.
In a worker session (`AGENT_WORKER` set) it does nothing, `seal` included: the hook runs outside the worker's sandbox, so it could read through a link to a file the sandbox denies.
The local review and CI still run.
