`claude-hooks ready-check <pr>` is a command, not a hook: it tells whether a PR is ready for the user's merge, and never merges.
It reads the PR with two `gh` calls and prints one `PASS|FAIL|WARN|INFO <check>: <detail>` line per check, then `VERDICT: PASS|FAIL`; it exits 1 on a failing verdict and 2 when it cannot read the PR.
A PR passes when:

- it is not a draft;
- every run of a check is green unless a later one replaced it: a cancelled run once a newer one started, any other run once a newer one of the same event started after it ended.
  Two runs side by side both count, as do the runs of two events (`push` and `pull_request`), and a skipped run replaces none.
  A head with more than 100 checks fails, since only the first 100 are read.
  A failed `PR size` on a branch the `size-waiver` file lists is left out (with a `WARN` line);
- the `claude-review` status of the head commit is a success that counts no important finding, and the newest review round is on that commit.
  A round is the record on the second line of the poster's summary comment (read among the first and last 100 comments, and ignored when someone other than the bot wrote or last edited it), or, when the comment could not be written, a posted review that opens with the poster's heading.
  The count is the text after the last `; ` of the status description (the whole description when it holds none), so a verdict CI kept from an earlier head (`Verdict kept from <sha>; 2 important finding(s)`) counts its importants.
  With `REVIEW_DISLIKE_LOGINS` set in the default branch's `.claude/project.env`, an important a listed login gave a 👎 leaves that count, at the cost of one more `gh` call on a head where a counted finding has a 👎. The findings counted are those of the hidden `review-counted` line of the summary comment, for the head or the commit a kept verdict names. The status names that commit by 7 characters, which another commit can share, so the line's full commit id must also be one the bot posted a review on; a kept verdict whose commit has no bot review subtracts nothing until a `@claude review` comment runs a new round. Nothing leaves the count unless that line lists as many findings as the status counts and was written after the last round that had to post its verdict as a review. One is ruled only when each of the bot's inline comments marked with it has such a 👎, and one someone else edited has none. Its thread must still be resolved.
  A success `Verdict kept from <sha>; …` also covers the review line when `<sha>` is the commit of the newest review round: CI keeps a verdict on a head it runs no round on, and `board` does not call that head stale. A kept verdict that names an older round fails the line; a `@claude review` comment runs a new one.
  Without a success there, the `claude-review`, `review` and `importants` lines also pass, and say so, on a PR comment whose whole text is `/approve <full 40-character head id>` in lowercase, from a user (never a bot) who is its owner, a member or a collaborator, among the newest 100 comments; that comment also excuses a `claude-review` status that makes the merge state `UNSTABLE`.
  A failing `review` line then prints the comment to post.
  The same three lines, and that merge state, also pass on a pending `Not reviewed (small): …` status posted for this PR (its link ends with `?pr=<number>`), on a PR with no review round posted, while the default branch's `.claude/project.env` sets `REVIEW_SMALL_PR_LINES`, which costs one more `gh` call on such a head;
- every review thread is resolved;
- the merge state is `CLEAN`, or `UNSTABLE` while the check runs are green and no commit status is red;
- the body holds the layout of the `pr-description` template, and neither the title nor the body holds an em or en dash.
  The layout, written once in `body_layout` of `ready_check.rs`: the four headings (`## Goal`, `## What changed`, `## Done`, `## Merge danger`); after `## Merge danger`, a line that is only `Closes #N`, `Part of #N`, `Refs #N` or `No issue`, with no period; a `Proof: <test|check|removal>: <evidence>` line after a blank line, as the last line of the body; no line that opens with `Generated with` (a footer is left out when the last line is looked for).
  A comment GitHub hides does not count, and it is only one that opens a line (an indent of up to 3 spaces, then `<!--`) outside a fenced block: it runs to the first line holding `-->`, or to the end of the body when none does. A `<!--` anywhere else is text. A fence opens on a run of 3 or more backticks or tildes and closes on a run of the same character at least as long, with nothing after it.

`claude-hooks ready-check --body-file <file> [--branch <b>]` checks a draft before the PR exists, with no `gh` call: the `body` and `dashes` lines of the rules above, on the file (a link or a missing file exits 2), then `VERDICT`.
With `--branch`, a `size` line counts the branch's production lines over its merge base with `origin/<trunk>` as `claude-hooks added-lines` does for the `PR size` job, the one source of the cap.
That job reads the skip keys and the diff attributes from the base branch, so a branch that edits either can count lower here than in CI.
It fails at the cap (800, or 1,001 when every changed file is `.md`), and from 400 lines when the body has no line that starts `Size:` followed by why the PR cannot split, wherever it stands.
A branch the `size-waiver` file lists gets a `WARN` line at the cap instead of a failure.
