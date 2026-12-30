# `app-token`

Event: run by [`watch`](watch.md) each cycle and by [`worker-launch`](worker-launch.md), with `GITHUB_APP_ID` set

Mints an installation token of the GitHub App for origin's repository alone, into `gh-config/hosts.yml` (mode 0600) in the state directory, the `gh` configuration workers read.
The file's first line records the App id and repository (origin's push URL) the token was minted for. [`post`](post.md), [`thread`](thread.md) and `worker-launch` use no token recorded for another pair, or with no record.
A token lives an hour: one under half an hour old, recorded for this pair, is kept; any other is minted again, unless another checkout holds it.
The file's second line records the main checkout that minted the token. Two checkouts may share a state directory: the verb exits 2, naming the other one, when the saved token is for another pair and that checkout still sets `GITHUB_APP_ID` or its `project.env` cannot be read, and `worker-launch` then refuses. Give the second checkout its own `AGENT_WORK`, a folder directly under `~/.agent-work/`, or, if the first no longer uses the directory, close its `watch` window, stop its workers and delete the file.
Two checkouts of one repository and App share the token, and only the last to mint is recorded: when that one changes its origin or App, or no longer holds the token, another still using it is not protected. A path with a control character is not recorded, so its token is not held. A checkout that lost the file, to one on an older `claude-hooks` for instance, has running workers that keep reading it.
When the mint fails, `worker-launch` goes on with a token of this pair under 55 minutes old; the verb itself exits 2.
It alone reads the App's private key, `private/github-app.pem` in the state directory, and runs outside any sandbox.
The requests go to `curl` on its standard input, so no process argument holds a token.

With `GITHUB_APP_ID` unset it does nothing.
It exits 2 in a worker, on an argument, outside a repository, with no state directory, on an id that is not a number, with no key, and when GitHub refuses.
