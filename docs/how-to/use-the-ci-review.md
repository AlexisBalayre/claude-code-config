# Use the CI review from another repository

Call this template's [CI review workflow](../../.github/workflows/claude-code-review.yml) from your repository instead of copying it. The review tooling and the review plugin come from the commit you pin; your repository holds neither.

## 1. Prepare your repository

The workflow runs on github.com only, not on GitHub Enterprise Server.

```bash
# 1. Install the Claude GitHub App at https://github.com/apps/claude
# 2. Mint a token and store it as a repository secret
claude setup-token && gh secret set CLAUDE_CODE_OAUTH_TOKEN
# 3. Create the branch the run records go to
git push origin "$(git commit-tree "$(git hash-object -t tree /dev/null)" -m 'review-metrics: init')":refs/heads/ci/review-metrics
```

## 2. Add the workflow

Save this as `.github/workflows/claude-review.yml` on your default branch:

```yaml
name: Claude Code Review
on:
  pull_request:
    types: [opened, ready_for_review, synchronize]
  issue_comment:
    types: [created]
jobs:
  review:
    permissions:
      contents: write
      pull-requests: write
      issues: write
      statuses: write
    uses: AlexisBalayre/claude-code-config/.github/workflows/claude-code-review.yml@<full commit sha> # <release tag>
    secrets:
      CLAUDE_CODE_OAUTH_TOKEN: ${{ secrets.CLAUDE_CODE_OAUTH_TOKEN }}
      REVIEW_TICKET_TOKEN: ${{ secrets.REVIEW_TICKET_TOKEN }}
```

- **`permissions`** is the ceiling for every job of the review, each of which asks for less. A missing one fails the run at start.
- **`REVIEW_TICKET_TOKEN`** is only for [tickets in another tracker](../../README.md#the-ci-review-pipeline); drop the line otherwise.
- **No `concurrency` block.** The review queues its own runs per PR.

## 3. Pin and bump

Pin the full commit sha of a [release](https://github.com/AlexisBalayre/claude-code-config/releases), with its tag as a comment. The sha brings the workflow, the review tooling, the plugin and the pinned Claude Code together, and all of them run with your token: read the compare before you move it. Dependabot's `github-actions` ecosystem proposes the bump.

## Who can trigger it

Only the repository owner: the person who opened or pushed to the PR, or who commented `@claude review`. Anyone else's run is skipped. An organisation is the owner of its repositories and matches no user, so they need the variable below.

To let anyone with write access trigger the review, set a repository variable in your repository. Every review they start is billed to the token above.

```bash
gh variable set REVIEW_ALLOW_WRITE_ACTORS --body true
```

The workflow then takes a run whose author GitHub names an owner, a member or a collaborator (the commenter on a comment, the PR's author on a push), and its gate first asks the API that both the actor and whoever started the run have `write` or `admin`. An API error other than "not found" fails the run. Unless the variable is `true`, nothing changes. Its limits:

- Someone GitHub names a member or a collaborator but who cannot write is refused only after their run has taken the PR's place in the queue, where it can cancel a waiting review.
- GitHub may report a member whose organisation membership is private as a contributor, whose runs are skipped.
- A push from a fork gets no secret, so a writer's is skipped: ask with `@claude review`.
- Re-running one job of a run another writer started is skipped: re-run all jobs.
- The review cut and overrule comments count only from the repository's owner. GitHub may name no user as the owner in an organisation repository, and then they do nothing there.

### A GitHub App the agents post as

When agents open PRs as a GitHub App, name its bot in a repository variable:

```bash
gh variable set REVIEW_APP_BOT --body '<app slug>[bot]'
```

A PR from a branch of your repository that this bot opens or marks ready is then reviewed, billed to the token above, and no other bot's is. The bot's comments, `@claude review` included, and its pushes start nothing, and only the bot itself or the owner can re-run its review. Whoever holds a token of the App can therefore start a paid review by opening a PR from a pushed branch.

## Read the summary comment

The comment opens with a confidence score out of 5, an impact tag, a merge verdict and the counts of important, minor and refuted findings. The score is the model's, held to 3 while an important finding blocks. A round that judged no score shows the last one as `carried from round N on <commit>`. After a round with no verdict, or a partial pass on a head no full round judged, the verdict reads `not reviewed at this head`. A head the review skips (held, or past the round limit) leaves the comment as it was, so check the commit the score names.

## How many pushes it reviews

A push is reviewed only while the PR has had fewer than 5 review rounds; after that a push leaves `claude-review` pending until a `@claude review` comment, unless the head already holds a verdict posted for this PR; another PR's verdict on a shared commit turns `pending`. A comment is always reviewed, and its round counts toward the 5, a partial one included. A round that errored does not count. To change the number, set a repository variable in your repository:

```bash
gh variable set REVIEW_MAX_ROUNDS --body 1
```

With `1`, a push is reviewed only while the PR has had no round. A value of `0`, or one that is not a whole number, counts as 5.

A push never cancels a running review: it waits behind it, and a later push replaces the waiting run.

## Hold each push for a comment

Off by default. Set the key in `.claude/project.env` on your default branch:

```bash
REVIEW_HOLD_READY_PUSHES="true"
```

A push to a ready PR then starts no model review, before the first round too: the new head gets a pending `claude-review` status that says to comment `@claude review`. Opening a PR and marking it ready are reviewed as before, so a PR put back to draft is reviewed when it is marked ready again. A push that only rebases, or only fixes the minors of a clean round, still keeps its verdict when that round was reviewed against the PR's current base, as does a head whose `success` for this PR already stands (a reviewed head left `failure` is held); another PR's `success` on a shared commit turns `pending`. A small PR under `REVIEW_SMALL_PR_LINES` with no round keeps its `Not reviewed (small)` status. Two limits:

- A push still cancels an `@claude review` run that is waiting, and nothing then reviews the new head until you post the comment again.
- A push that lands while a review is starting can stop that run, and the new head is held: comment again.

## After a change of base

A verdict computed against the old base must not let a retargeted PR merge. This template's [base-change workflow](../../.github/workflows/claude-review-base-change.yml) marks the head's `claude-review` status `pending` when a PR of the repository itself changes base; `@claude review full` then reviews it against the new base. The reusable workflow does not bring this marker: copy that file to your default branch (it checks out nothing and needs no secret), or comment `@claude review full` after each change of base.

A fork PR, a PR in conflict with its new base, and a PR where neither the head nor the new base holds that file (retargeted onto an older branch, say) are reached only through the workflow's `pull_request_target` trigger, which [GitHub blocks on public repositories by default](https://github.blog/changelog/2026-11-02-pull_request_target-blocked-by-default-december-2/). Private and internal repositories are not affected. While it is blocked, such a PR keeps its old `success`, also after a later push to the base removes the conflict: comment `@claude review full`. Each blocked event also adds a run that fails at startup to the Actions tab. Two ways out:

- Allow the event for this one file. In the repository's Settings, Actions, Policies, create an Active policy that targets only `.github/workflows/claude-review-base-change.yml` and whose "Restrict events" permits both `pull_request` and `pull_request_target`. An organization's or enterprise's policy can still block the event. Two points are inferred from GitHub's documentation, not tried here: a policy that targets every workflow and lists one event blocks the others, and a policy limited to one file lifts the default block for that file alone. The workflow then runs on forks' PRs with `statuses: write`; it checks out nothing and writes a `pending` status only.
- Delete the `pull_request_target` trigger from your copy: the failed runs stop, and fork and conflicted PRs stay uncovered. `tools/review`'s test of the file expects both triggers.

With the event allowed, a fork push to a head that holds a `success` turns it `pending` too, as does reopening a fork PR, since that `success` can date from before a change of base. Not covered, event allowed or not:

- A fork PR whose head's latest `claude-review` status is another PR's, such as one never reviewed that borrows that PR's commit, keeps it through a change of base: the fork's author picks the head, so the marker leaves another PR's status there.
- A PR from the repository itself that pushes back to an old head after a change of base gets that head's old `success` back when no review runs on the push: on a conflicted or draft PR, a push by someone [who cannot trigger the review](#who-can-trigger-it), or one made while the PR is closed.
- A write that fails leaves the old verdict until the next review run.

## Rule a finding a false positive

Off by default. List the logins whose 👎 rules, separated by spaces or commas, in `.claude/project.env` on your default branch:

```bash
REVIEW_DISLIKE_LOGINS="your-login"
```

A listed login's 👎 on an inline finding then does two things:

- `claude-hooks ready-check` stops counting it, at once. The `claude-review` status keeps its count until the next round.
- Later rounds neither post nor count a new finding under the same rule on the same line of the same file, on the PR the 👎 was given on or on any other PR of the repository, also after the first one closes. That reach is the design: a 👎 rules what the code says, not where it was raised. To narrow it, list no login. It is also bounded: a round reads the repository's newest 3000 review comments and all of its own PR's, so a 👎 on an older comment of another PR suppresses nothing, and the summary comment says when a round stopped there. A finding carried from an earlier round of its own PR is dropped only by the 👎 on its own comment, on that PR. A finding that cites no rule, sits on a line its file holds more than once (indentation aside) or whose comment had to go on another line has no such match: raised again as a new finding, it is posted and counted again. Each round's summary comment lists what it suppressed.
- A round that dropped a finding writes it out of the record, so taking the 👎 back afterwards does not bring it back: ask for a full round with `@claude review full`.

Each finding is ruled on its own. One that reads exactly like another of the same file on the PR, new or carried, gets a number after its description. When the earlier comments cannot be listed, every new finding gets the reviewed commit instead.

Only inline comments can be ruled, and only those posted while the key is set. A finding the review lists in its summary, because no changed line anchors it, cannot be. Anything holding a listed login's GitHub token, an agent in a session included, can rule a finding wrong.

## Record the 👎 on closed pull requests

A 👎 given after a PR is merged or closed starts no round, and GitHub starts no workflow for a reaction. A second workflow reads them on a schedule. This template runs [its own](../../.github/workflows/claude-review-dislikes.yml); in your repository, save this as `.github/workflows/claude-review-dislikes.yml` on your default branch:

```yaml
name: Claude review dislikes
on:
  schedule:
    - cron: "30 6 * * 1"
  workflow_dispatch:
jobs:
  record:
    permissions:
      contents: write
      pull-requests: read
    uses: AlexisBalayre/claude-code-config/.github/workflows/claude-review-dislikes.yml@<full commit sha> # <release tag>
```

- **What.** Each inline finding of a merged or closed PR with a 👎 from a login in `REVIEW_DISLIKE_LOGINS`, given before or after it closed, becomes one file, `dislikes/<comment id>.json`, on `ci/review-metrics`: the PR, the comment, the finding's file, id, reviewer area and text, and who gave the 👎 and when. With the key unset, nothing is recorded.
- **When.** On your cron, here Mondays at 06:30 UTC, and on `gh workflow run claude-review-dislikes.yml`. A run from another branch is skipped.
- **Once.** A file is never rewritten: a 👎 taken back, or one another login adds later, changes nothing.
- **Limits.** Only inline comments posted while the key was set count, among the repository's newest 3000 review comments; the run warns when it stopped there. GitHub can delay a scheduled run, and turns a public repository's schedules off after 60 days without activity.

The weekly review retro (`review-retro.yml`) reads these files and counts each as a false positive against its finding's reviewer area.

## Optional files

The review reads `.claude/review-manifest.md` and `.claude/project.env` from your repository when they exist, and runs without them.
