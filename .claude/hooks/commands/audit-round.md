# `audit-round <worker> [--body <file>] [--title <text>]`

Event: run by the lead

From the main checkout, audits a worker's round before its push in one command, and prints, in order: `head:` and `base:` (as `store` does, see [`store`](store.md)); one line for each commit from the base to the head, `<id> Agent-Session: <worker|MISSING> <subject>`; the `diff --stat` of the base against the head; the lines of [`audit`](audit.md) over the same range (and over `--body`, read as `--text` is, and over `--title`, the PR title as given, at `title:1`; pass both); a `trailer:` line, a `dash:` line and a `body:` line; and one last line, `PASS`, or `FAIL: ` and the failed checks among `trailer`, `audit`, `dash` and `body`, in that order.

`<worker>` is `<handle>-<N>`, and its branch is the one `worker-launch` names for the issue: `<WORKTREE_BRANCH_PREFIX>/issue-<N>` or `issue-<N>-<slug>` (the prefix is `feature` by default), read from the main checkout's repository. It exits 2 when no such branch exists or when more than one does. The checks:

- `trailer`: each commit carries an `Agent-Session` trailer whose value is exactly `<worker>`, the test `grant allow` makes of a push, so `w-1 (rebased)` is no match.
- `audit`: any `AUDIT hit` line but a `dash` one. The terms are read from `audit-terms.txt` in the `private/` directory of the state directory when it exists, with no flag, and no term is printed: a hit is `AUDIT hit term #<n> <place>`, where `<n>` is the term's number among the non-blank lines of the file (the first is `#1`). Only a missing file means no terms: any other failure to see it exits 2.
- `dash`: an `AUDIT hit dash` line, an em or en dash in the diff, a commit, the body or the title.
- `body`: with `--body`, the PR body has the layout of the `pr-description` template: the four headings; after `## Merge danger`, a line that is only `Closes #N`, `Part of #N`, `Refs #N` or `No issue`; a `Proof: <test|check|removal>: <evidence>` line after a blank line, as the last line of the body; and no `Generated with` footer. It is the layout check `ready-check` makes of a PR, from the same function, and an HTML comment GitHub hides does not count. Without `--body` the line reads `body: skipped (no --body)` and fails nothing.

It reads only the lead's store, never the worktree. It exits 0 on `PASS`, 1 on `FAIL`, and 2 on a usage error, in a worker session, from inside `.worktrees/`, on a worker name that is not `<handle>-<N>`, on no branch or more than one for the issue, on a repeated or incomplete option, when the store cannot read the range, and on a `--body` or terms file it cannot read or that is a link.
