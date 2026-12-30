# Post on GitHub as a bot

With `GITHUB_APP_ID` set, the comments, issues and PRs your workers and lead write show as a GitHub App's bot, so none of them reads as yours.
Commits and pushes keep your name and key, and a merge you approve uses your login.

## Create the App

1. In your account's settings, under Developer settings, create a [GitHub App](https://github.com/settings/apps/new) with no webhook, and install it on this one repository.
2. Give it these repository permissions, and no other:

   | Permission | Access |
   | :--------- | :----- |
   | Metadata | read |
   | Contents | read |
   | Commit statuses | read |
   | Checks | read |
   | Actions | read |
   | Issues | read and write |
   | Pull requests | read and write |

   Contents write would let the bot merge and push.
3. Generate a private key, and move the downloaded file to `private/github-app.pem` in the state directory (`~/.agent-work/<repository folder name>/` unless `AGENT_WORK` says otherwise), with `chmod 600`. Every worker launch on your machine denies reads of `~/.agent-work/*/private`; a state directory moved elsewhere by `AGENT_WORK`, and a project on an older `claude-hooks`, are not covered.

## Turn it on

1. Set `GITHUB_APP_ID` to the App's numeric id in the main checkout's `.claude/project.env`, and empty `WORKER_GH_TOKEN_FILE`.
2. Close any open `watch` window, then start `.claude/bin/claude-hooks workers`: the new window renews the token, which lasts an hour. With no window open, [`claude-hooks app-token`](../../plugins/guards/docs/commands/app-token.md) renews one 30 minutes old or more, or minted for another App or repository that no other checkout holds; a worker whose `gh` answers 401 holds an expired one.
3. Relaunch the running workers.

A worker then gets none of your GitHub tokens: the launch unsets the variables that hold one, and refuses a settings `env` that holds one and an `allowRead` entry that reopens `~/Library/Keychains`, `~/.netrc`, a git credential store or a `hosts.yml` of `gh` holding a token. A token you keep in another file, such as `~/.npmrc`, `~/.docker/config.json` or a shell profile, is not checked, and stays readable where the file is.
The origin has to be SSH: over HTTPS with `gh` as Git's credential helper, a worker's push would go as the bot and be refused.
The lead writes through [`claude-hooks post`](../../plugins/guards/docs/commands/post.md), and its `gh` writes are denied.
`gh pr ready`, resolving a review thread, `@claude review`, approvals and merges stay yours.
A write to another repository is yours too: run it in your own terminal.

## Answer on GitHub

With the bot on, you can also approve a plan, answer a question or ask for a change on the worker's issue or PR.

1. Relaunch every running worker first: one launched before the App holds your login.
2. Set `GITHUB_APPROVERS` to your login, and any other whose word counts, in the main checkout's `.claude/project.env`.
3. Restart the `watch` window. Only comments posted after its first cycle count.

Reply to the bot's comment in a new comment in the conversation, without editing it: a pull request review and its inline comments do not count. A comment that is exactly `/approve-plan` approves the newest plan on the issue; any other comment is feedback. A `needs-answer` label marks a thread that waits for you.
Merges, grants, force pushes, settings or hook changes and anything private stay in the terminal. [What it leaves open](../explanation/security-model.md).

## The paid review

The review runs for a PR the bot opens or marks ready only when the repository variable `REVIEW_APP_BOT` names it: see [the App the agents post as](use-the-ci-review.md#a-github-app-the-agents-post-as).
The lead marks a worker's draft ready under your login, which starts the review as before.

Where branch protection requires an approving review, a bot's approval counts, so a leaked token could supply it: [what a leaked token can do](../explanation/security-model.md).
