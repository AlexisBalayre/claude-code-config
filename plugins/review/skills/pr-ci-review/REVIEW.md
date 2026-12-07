# Review rules

What a review round asks of the author and when a PR is ready to merge. `pr-ci-review` reads this file to carry findings forward; `address-review-comments` reads it to answer them. CI loads this plugin from the default branch, so a PR cannot rewrite the rules it is reviewed under.

## 1. Rounds

- A round is one review of a head: the first is full, and a push after it gets an incremental review of the delta, except that every third reviewed head is full again (heads 1, 4, 7; a quick, area-restricted or errored review is not counted). `@claude review full` asks for a full one. Every round after the first carries the open importants forward. A push that only rebases the PR is no round: the preflight copies the old head's `success` verdict to the new head when the patch is identical. So is a push that only rewrites the lines of the nits the old head's own round listed, adding no more lines than it removes, when that round listed no important and left no earlier one unresolved: the verdict is kept, never chained from a head that was itself kept. A carry never overwrites a head that already has a verdict or a record of its own. A kept verdict's status reads `Verdict kept from <sha>; <count text>`.
- Minors (`nit`, `pre-existing`) never block and need no reply. The review lists at most 5 (`REVIEW_MAX_MINORS`) and counts the rest.
- The author fixes each blocking `important` (§2), then pushes; the push starts the next round, up to 5 completed rounds per PR (`REVIEW_MAX_ROUNDS`). After that a push is not reviewed: the `claude-review` status stays pending until a `@claude review` comment runs another round.
- A clean round ends the rounds: do not push again to draw another review.
- Merge the base into the branch only when GitHub reports the PR `CONFLICTING`, or in a push you were making anyway: a merge commit alone buys a paid round that reviews nothing of yours.

## 2. Importants block

- On the full round a head gets by its turn (§1), a new `important` blocks only when its lines touch what changed since the last reviewed head. The others are listed in the review body as on code an earlier round read, count for nothing and are not carried. A `security` one, one with no file or line, and every one on a first round, a requested full review, or after a rebase or force-push, blocks.
- An `important` is fixed before merge. Only the repository owner (`authorAssociation` `OWNER`) may cut it to a follow-up issue or overrule it, in a conversation comment with a line `review-cut: <file:line> #<issue>` or `review-overrule: <file:line>`; the PR says so. A cut counts on a carried important, on any round after the one that raised it; a later full round can raise it again as new, and the owner then cuts it again. The fix lands with the test that fails without it.
- An author who holds a finding wrong challenges it with code evidence, in its thread or in one PR comment: the file and line that show the claim does not hold. The next round reads that answer, but only a fix on the head, or the owner's cut or overrule above, resolves the finding in the record.
- The user decides a challenge the evidence does not settle. Their 👎 on the bot's comment is the record of a finding ruled wrong.

## 3. Merge

A PR is ready when the latest full review on its head has zero open importants, apart from one the user ruled wrong or the owner cut to an issue (§2). The `claude-review` commit status carries that verdict: a quick or area-restricted round is partial and leaves the status to a full pass. An open minor never counts.
