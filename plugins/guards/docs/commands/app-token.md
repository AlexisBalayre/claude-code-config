# `app-token`

Event: run by [`watch`](watch.md) each cycle and by [`worker-launch`](worker-launch.md), with `GITHUB_APP_ID` set

Mints an installation token of the GitHub App for origin's repository alone, into `gh-config/hosts.yml` (mode 0600) in the state directory, the `gh` configuration workers read.
The file's first line records the App id and repository (origin's push URL) the token was minted for. [`post`](post.md), [`thread`](thread.md) and `worker-launch` use no token recorded for another pair, or with no record.
A token lives an hour: one under half an hour old, recorded for this pair, is kept; any other is minted again.
When the mint fails, `worker-launch` goes on with a token of this pair under 55 minutes old; the verb itself exits 2.
It alone reads the App's private key, `private/github-app.pem` in the state directory, and runs outside any sandbox.
The requests go to `curl` on its standard input, so no process argument holds a token.

With `GITHUB_APP_ID` unset it does nothing.
It exits 2 in a worker, on an argument, outside a repository, with no state directory, on an id that is not a number, with no key, and when GitHub refuses.
