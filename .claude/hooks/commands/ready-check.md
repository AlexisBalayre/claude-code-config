`claude-hooks ready-check <pr>` is a command, not a hook: it tells whether a PR is ready for the user's merge, and never merges.
It reads the PR with two `gh` calls and prints one `PASS|FAIL|WARN|INFO <check>: <detail>` line per check, then `VERDICT: PASS|FAIL`; it exits 1 on a failing verdict and 2 when it cannot read the PR.
A PR passes when:

- it is not a draft;
- every run of a check is green unless a later one replaced it: a cancelled run once a newer one started, any other run once a newer one of the same event started after it ended.
  Two runs side by side both count, as do the runs of two events (`push` and `pull_request`), and a skipped run replaces none.
  A head with more than 100 checks fails, since only the first 100 are read.
  A failed `PR size` on a branch the `size-waiver` file lists is left out (with a `WARN` line);
- the `claude-review` status of the head commit is a success that counts no important finding, and the newest posted review is on that commit.
  Without a success there, the `claude-review`, `review` and `importants` lines also pass, and say so, on a PR comment whose whole text is `/approve <full 40-character head id>` in lowercase, from a user (never a bot) who is its owner, a member or a collaborator, among the newest 100 comments; that comment also excuses a `claude-review` status that makes the merge state `UNSTABLE`.
  A failing `review` line then prints the comment to post;
- every review thread is resolved;
- the merge state is `CLEAN`, or `UNSTABLE` while the check runs are green and no commit status is red;
- the body holds the four headings and the `Proof:` line of the `pr-description` template, with no line that opens with `Generated with`, and neither the title nor the body holds an em or en dash.
