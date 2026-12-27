# `post <gh args>`

Event: run by the lead

Runs `gh` with the token of the GitHub App in `GH_TOKEN`, so a comment, issue or PR shows as the App's bot ([how to set one up](../../../../docs/how-to/post-as-a-github-app.md)).
The token reaches the App's one repository: a call on another one is the user's, with `gh`.

It exits 2 on no argument; on `auth`, `alias`, `config` and `extension`, which can print the token or change `gh`'s setup; on a merge, which uses the user's login; on an approving review, which is the user's own; with `GITHUB_APP_ID` unset; and with no token under 55 minutes old, naming `claude-hooks workers`, whose [`watch`](watch.md) renews it.
The refusals of merges and approvals read the arguments' text, so a body in a file or a GraphQL query read from one passes: the App's permissions bound what it can do.
A worker is denied it: its `gh` is the bot already.
