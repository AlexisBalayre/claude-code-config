# Review tooling

The deterministic half of the CI review pipeline. The model half lives in
the [`review` plugin](../../plugins/review/skills/pr-ci-review/SKILL.md): the `pr-ci-review`
orchestrator and the `plugins/review/agents/review-*.md` manifests (reviewers + validator + adjudicator); the wiring is
[`.github/workflows/claude-code-review.yml`](../../.github/workflows/claude-code-review.yml).

## Design

**The model never writes to the PR.** It emits a structured record (schema generated from
[`src/review-metrics.schemas.ts`](src/review-metrics.schemas.ts), the single source of truth),
and the poster renders that record: `important` findings as inline comments anchored to the
diff, everything else (at most `REVIEW_MAX_MINORS`, default 5, nits and pre-existing by file and line, the rest counted; refuted findings) in collapsed sections of one
summary comment the poster edits each round, plus a `claude-review` commit status on the head SHA.
That comment opens with a confidence score out of 5, an impact tag, a merge verdict and the counts
of important, minor and refuted findings. An important holds the score to 3. A round that judged no
score shows the last one, marked as carried with its round and head; a round with no verdict, or a
partial pass on a head no full round judged, never reads "safe to merge". A round the preflight
skips (a held head, a kept verdict, a spent budget) leaves the comment as it was.
Each inline comment is posted on its own; a review with a body is posted only to carry the whole
verdict when the summary comment cannot be written. A quick or area-restricted pass, or a round with no verdict, writes the
comment's "Latest pass" block and keeps the last full verdict; a partial pass also marks a head
with no `claude-review` status, or one posted for another PR, pending. The comment's second line records the reviewed commit and the
round number, which `ready-check` and `board` read; they ignore a comment someone other than the bot
wrote or last edited. Splitting the writer out of
the model buys three guarantees a model-posted review cannot make:

- **A dead run is visible.** The poster runs on `always()`: a run that failed to start its
  sandbox or died mid-flight still leaves a "this PR has not been reviewed" verdict and a red
  status, instead of the green silence that reads as a clean review.
- **Injection has no channel.** The model's permissions are read-only, set in managed settings
  no file in the PR can widen; a PR whose diff tells the reviewer to post something has nothing
  to post with.
- **Anchoring is arithmetic, not judgment.** [`src/diff-anchor.utils.ts`](src/diff-anchor.utils.ts)
  maps each finding onto a line GitHub will accept, relocating out-of-diff findings to the
  nearest changed line with a `Re: file:line` prefix (suggestions turn inert on relocation).
  A range of added lines, 20 at most, gets a comment that spans it; a suggestion on any other
  range is inert.

## The scripts

| Script | Workflow step | What it does |
| :----- | :------------ | :----------- |
| `review-preflight.script.ts` | before the model | Asserts the tree is the PR's clean current head, resolves the merge base, and decides **full vs. incremental** against the prior record on `ci/review-metrics` (same-SHA retriggers skip, first posting a pending status over a `success` or `failure` posted for another PR; rebases, force-pushes, and deltas with a merge of anything but the base resolve to full, while a delta whose merges only bring the base in is reviewed from the prior head replayed onto the base, a commit the model job rebuilds under the same SHA (`replay-rebuild.script.ts`) before the review; a quick or area-restricted review is never the prior). Every round with a prior record names it, a full one included, so open importants carry. A push that only rebases the PR, or changes only the lines of its own round's nits when that round listed no important, keeps the old head's verdict (`Verdict kept from <sha>; <count text>`) with no round, when the old head's status was posted for this PR: its link ends with `?pr=<number>`, since a status belongs to the commit, which two PRs can share. A rebase carry also needs a new head with no record of this PR. A push on a PR with `REVIEW_MAX_ROUNDS` (a repository variable, default 5) non-errored records skips the review and posts a pending `claude-review` status, unless the head holds a `success` or `failure` posted for this PR; a comment always runs. With `REVIEW_HOLD_READY_PUSHES="true"` in the default branch's `.claude/project.env`, a push that keeps no verdict skips the review too, with a pending status that names `@claude review`. With `REVIEW_SMALL_PR_LINES` set in the default branch's `.claude/project.env`, a PR with no round yet, under that many changed lines (lockfiles, by their exact names, aside) and touching no never-small path (`.github/`, `.claude/`, `tools/hooks-rs/`, `tools/review/`, `plugins/guards/`, `plugins/lead-board/` and `plugins/review/` (also under `vendor/claude-code-config/`), `setup.sh`, any `.gitattributes`, `REVIEW_NEVER_SMALL_PATHS`), gets a pending `Not reviewed (small): N changed lines` status instead of a review; a comment still gets one, and so does every PR until `ci/review-metrics` exists. It also parses the depth and areas a `@claude review` comment asks for. |
| `review-conversation.script.ts` | before the model | Writes the PR's comments, reviews and review threads, with their resolved state, as JSON lines, one object a line, up to 64 000 bytes, the owner's entries kept first, then the reviews with text. The model reads that file: its managed settings deny `gh` reads of the PR's comments and reviews. |
| `print-schema.script.ts` | before the model | Emits the structured-output contract as JSON Schema for `--json-schema`, generated from the zod source so the contract cannot drift. |
| `post-review.script.ts` | after the model, `always()` | The review's only writer: posts each anchored inline comment on its own (a refused one's finding goes in the summary), edits the PR's summary comment, and pins the `claude-review` commit status. When the PR's base is no longer the one the preflight resolved, or cannot be read, that status is `pending` (`base changed from <ref>; comment @claude review full`) instead of the verdict; the base is read again after a verdict is written. Findings that share file, lines and `rule` are one, here and in the record, and a review step the usage limit failed names the reset time. A round whose orchestrator tried `gh pr view` for the title and body, with none known from the execution log to have succeeded, is no verdict. It carries the owner's cuts and overrules itself: an entry an earlier record closed that way stays closed while the owner's marker comment stands, whatever the model returns, and one the model calls cut or overruled with no standing marker is reopened, unless it has no file or line a marker could name. On a `@claude review` comment, it also picks the reaction the workflow leaves there. |
| `review-metrics.script.ts` | after the poster, `always()` | Builds the normalized run record (findings, refutations, mode, requested depth and areas, reviewers returned, cost and its split by model, the orchestrator's tokens, the tool calls its permission rules refused, `is_error` with its `incomplete_reason`, each Agent call's model and effort, the preflight's diff type and the adjudicator calls that did not fail, with a process issue for a reviewer under the model floor, a mismatched tier list, a skipped adjudicator call, or correctness at Opus medium on a mixed diff with no readable `Changed lines:` line) from the model output + execution log + poster hand-off; the workflow's fourth job appends it to the `ci/review-metrics` orphan branch for the `review-retro` skill. |

With `REVIEW_DISLIKE_LOGINS` set on the default branch, the poster marks each inline important
with a hidden id (and, where its line is the only one of its kind in the file, a fingerprint), gives no two findings of a PR one id,
and does not post or count one a listed login's 👎 has ruled a false positive, whichever PR of the repository the 👎 was given on, closed ones included, within the repository's newest 3000 review comments, the PR's own being read in full ([how it matches](../../docs/how-to/use-the-ci-review.md#rule-a-finding-a-false-positive)).
`ready-check` reads the same marks ([`src/dislikes.utils.ts`](src/dislikes.utils.ts)).
Weekly, `record-dislikes.script.ts` ([`claude-review-dislikes.yml`](../../.github/workflows/claude-review-dislikes.yml), no model) writes each such 👎 on a closed or merged PR to `dislikes/<comment id>.json` on `ci/review-metrics` ([what and when](../../docs/how-to/use-the-ci-review.md#record-the--on-closed-pull-requests)).

## Threat model, in short

CI review executes an LLM on untrusted PR content, so the defenses do not rely on the model
behaving: claude-code-action restores startup-read config (`.claude/`, `CLAUDE.md`,
`AGENTS.md`, `.mcp.json`, …) from the base branch before the model starts, preserving the PR's
copies unexecuted under `.claude-pr/` (`AGENTS.md`'s, by the workflow, under
`.claude-pr-agents/`), both of which the model may not read; `bin/strip-pr-context.sh` removes
the PR's symlinks, nested `CLAUDE.md`, `AGENTS.md` and `.claude/`, and local `origin/*` refs, and takes
`docs/conventions/` from the merge base; reviewers read the PR's versions with `git show HEAD:<path>`;
the model's permissions come from managed settings written before it starts, which discard
every repo and skill grant and allow only read verbs, with no `git checkout`/`git fetch`
(which could revert that restore); its shell runs in a sandbox that cannot write outside the
checkout or in `.git/hooks`, `.git/config` or `.git/info`, or reach any host but GitHub's API;
before each review `bin/probe-sandbox.sh` has one Haiku call show that the sandbox starts and refuses
those writes, with the same Claude Code binary as the review, which `bin/install-claude.sh` holds to
a sha256, and both start it through `bin/claude-guarded.sh`, so the session's `git` is
`bin/git-guard/git`: the seven read verbs, inside the checkout, under a pinned git
environment, and the probe fails unless it refuses `push`, `config` and `-C`; the file tools may not read `/proc` or `/sys`; these scripts run from a copy of the base branch's
`tools/review` (`git archive` of the base ref), never the PR's, so a PR cannot change the code
that holds a write token; the model runs in a job whose own token has read scopes only and
no `id-token`, so the action cannot mint an app token, the gate (preflight) and the poster in jobs of
their own, and the metrics branch in a fourth; the verdict crosses to the poster as an artifact,
which, unlike a job output, the runner does not drop when it holds a masked value, so
`bin/keep-verdict.sh` first replaces the job's token and the Claude token with `[redacted]`
(their literal values: an encoded copy passes); no pnpm cache is shared with the model's runs; and third-party actions are SHA-pinned because the workflow carries secrets
and a write token.

## Using it in your repo

Follow the setup comment at the top of the workflow: add the OAuth token secret and create the
`ci/review-metrics` orphan branch. Rules of your own that every reviewer must read go in
`.claude/review-manifest.md`, which the review reads from the default branch. The package is deliberately
standalone (no workspace, no shared config) so it drops into any repo layout and any stack: the
workflow installs Node and pnpm for this tool alone, whatever the host project builds with. Keep
it standalone even in a pnpm workspace: the workflow runs a copy of the base branch's `tools/review`, whose
`node_modules` links must resolve inside it.

Another repository can call the workflow instead of copying it, and then runs the copy of this
package at the commit it pins: [Use the CI review from another repository](../../docs/how-to/use-the-ci-review.md).

Verify locally with `(cd tools/review && pnpm test)` and `(cd tools/review && pnpm typecheck)`.

## Measuring recall

`review-eval.script.ts` scores the review against `eval/cases.json`: merged PRs replayed with one
regression planted in each, plus a clean PR that counts false positives. Every plant passes its
PR's own tests and typecheck, so a catch is the reviewers' alone. The cases are this repo's PRs;
replace them with yours.

```sh
(cd tools/review && pnpm exec tsx src/review-eval.script.ts)                      # print the plants, spend nothing
(cd tools/review && pnpm exec tsx src/review-eval.script.ts --run [--pipeline <ref>] [--budget <usd>] [--case <id>])
```

`--run` opens a draft PR per case under the replayed PR's own title and body, with the plant folded
into its commit (same author, dates and message, minus the `(#N)` that names the original), and
reviews it from a clone of that branch alone, where no ref holds the unplanted original. Nothing in
the PR, its branch or the folders around its checkout names the eval, the case or the plant: the
index files and `results.json` sit in a `review-eval-*` folder of the repo's git directory, which a
dry run removes and `--run` keeps for its results (delete it once read). The workflow skips drafts,
though a `@claude review` comment on one still starts a billed review. It runs `/review:pr-ci-review` on
the PR locally under the workflow's permission lock, read from the workflow itself, with the repo's
own grants dropped as CI drops them, but outside CI's sandbox. Then it grades the record, closes the
PR and deletes its branches; `results.json` is rewritten after each case, and the run ends with
recall over the planted cases and how many clean cases drew an important finding. A case with a
`spec` opens it as an issue whose title is the PR's, and the PR's body only closes it, with its
commits squashed under a bare subject, so the requirements reach the reviewer through the issue
alone; that is what spawns the requirements reviewer. The issue is deleted afterwards, which takes admin
rights on the repo: without them it is only closed, and the run prints the failed cleanup. `--budget`
caps the spend (default $10); a case whose run reports no cost is charged its cap (up to $5).
`--pipeline` picks whose `.claude/` and lock review, so two versions of the protocol score on the
same cases; that ref's hooks run on your machine unsandboxed, so point it only at a ref you trust.
`--case` runs one case alone, dry or not.
