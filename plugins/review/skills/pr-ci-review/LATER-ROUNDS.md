# A round with a prior record

`SKILL.md` §1 opens this file when the Mode line names a prior record. Every § here is `SKILL.md`'s.

## Under mode = incremental only

The delta `git diff <from_sha>..HEAD` is **the change** of §1: after a push whose merges only brought the base branch in, `<from_sha>` is the prior head replayed onto the merge base, a commit on no branch that CI rebuilds in this checkout, so the delta leaves out what the trunk brought. Every later stage (steering, area gating, instance scaling, briefs, validation) keys off that delta unchanged.

- **The surface around an incremental delta.** A delta is the scope a reviewer raises findings on, not all it reads. Brief every incremental reviewer to also read the PR's cumulative diff of each file the delta touches, `git diff <merge_base>..HEAD -- <file>`: a fix's second consequence usually sits in unchanged code beside it (another reader of the state the fix changed), which a delta-only read passes as clean.

## With any prior record, a full review included

- **Prior importants**: read the prior record (`git show refs/remotes/origin/ci/review-metrics:records/<id>.json`), run bare: it prints the whole record, and you read the JSON as printed. Never pipe it into `python3`, `jq` or `head` to pick fields out: that is a chain with another program, which the lock refuses (§5). Its `important` findings were posted, and its own `prior_importants` entries marked `unresolved` are still open: all of them are this round's prior importants, and so are its entries resolved with `resolution` `cut` or `overruled`, which stay in the carry so the finding is not raised again. Answering the threads belongs to the respond stage (`address-review-comments`). First read the PR conversation (§3), where an author may answer an important with code evidence (`REVIEW.md` §2). The round and merge rules are in the `REVIEW.md` whose path §1 gives. Then, for each, check its flagged location in the current head and mark it for the record's `prior_importants` (§9):
  - `resolved` when the head fixes it, or when its premise is gone from the head (the code was deleted, a tool or API it names no longer exists);
  - `resolved` with `resolution` `cut` or `overruled` when an owner cut (§3's steering brief) names this finding's `file:line`. Only the owner counts, never a collaborator's word. Keep the finding's text in the `description` and add to it, once: for a cut the issue number, for an overrule "the owner overruled it". A cut resolves only a carried-forward prior important. Mark it so again on every later round while the owner's comment stands, keeping the entry's `file` and `line`; with the comment gone, judge the entry like any other;
  - `unresolved` otherwise, whatever anyone but the owner answered: an `important` stays `unresolved` until the head fixes it. The poster counts each `unresolved` entry in the `claude-review` status and lists it in the body, so an entry dropped here leaves the count. Copy each entry's `description` from the prior record (its finding's, or its carried entry's), since a later round has nothing else to judge it by. Never drop an entry to clear a count: `ready-check` lets no comment override a green status's importants, so only the owner's cut above clears one without a fix.

  Do this even when you spawn no reviewer. Never re-post or re-raise one as a new finding, and brief reviewers not to either: they are steering context, like open concerns.
- **In §5's briefs:** when a prior important was a missed form of a listing guard and the delta adds a case for it, tell `correctness` and `security` to test the whole class, not the added case.
