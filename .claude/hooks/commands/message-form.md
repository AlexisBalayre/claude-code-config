# `message-form`

Event: `PreToolUse(SendMessage)`

Registered by `worker-launch` in a worker's settings only; the lead's messages are not checked.
Denies a worker's `SendMessage` whose first line is not `<sender> <TYPE> key=value ...`, with the expected form in the reason, so a message states its verdict and names a file under `handoffs/` instead of restating context in prose.
The sender must be the worker's own name (`AGENT_WORKER`).
The types and their required keys are `PLAN path=`, `DRAFTS dir=`, `VERIFY head=`, `GREEN head=`, `RED head= check=`, `PUSHED head= pr=`, `GRANT id=`, `APPROVE user="..." q="..."`, `Q` and `INFO`; further lines are free text, and `Q` and `INFO` need no key, so they are a bare line with the text below it.
A value holds no space unless it is quoted, and only `user` and `q` may be quoted.
A message that is a structured object (a shutdown or plan-approval reply) is not checked.
