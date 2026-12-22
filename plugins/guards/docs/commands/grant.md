# `grant show <id>`, `grant allow <id>`

Event: run by the lead

`show` prints the recorded call with every character outside printable ASCII escaped.
`allow` logs the call to `grants.log`, then writes the grant.
Run `allow` only on the user's word for that call.
Both refuse an id with no request: a withdrawn one (see [`message-form`](message-form.md)), a granted one or one past its window.
Before it allows a refused `git push` run on its own, from the main checkout, it checks the commit the request records against origin's tips as `ls-remote` lists them: each new commit carries the trailer `Agent-Session: <requesting worker>`, the branch merges cleanly onto origin's trunk, and the merge changes no `FROZEN_PATHS_REGEX` path without a `<branch> <path>` line in the file `AGENT_FROZEN_ALLOW` names.
A check that fails or cannot run refuses the grant with the reason and keeps the request.
A push in a script or a `bash -c` string is not checked.
