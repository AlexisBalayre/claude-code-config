# review

The multi-agent pull-request review of the claude-code-config template.

Install: `claude plugin install review --marketplace AlexisBalayre/claude-code-config --scope project`. The skill runs as `/review:pr-ci-review` and dispatches the reviewers by their namespaced names, `review:review-correctness` and so on: a bare agent name does not resolve from a plugin.

| Component | Use |
| --- | --- |
| `pr-ci-review` | The orchestrator a CI workflow runs: sizes the review, spawns the reviewers, validates and consolidates |
| `review-correctness`, `review-perf`, `review-qa`, `review-quality`, `review-requirements`, `review-security`, `review-simplicity` | The reviewers |
| `review-adjudicator` | The orchestrator's second opinion on the findings, on Opus, before it consolidates them |
| `review-validator` | Refutes findings that do not hold against the code |
| `bugs-hunt` | Run by hand: points four reviewers and the validator at one area of trunk code and files what holds, through `core:file-ticket` (install `core` too) |
| `review-retro` | Run by hand, or read by `review-retro.yml`: mines past review runs and proposes changes to the review setup |

`pr-ci-review` picks each reviewer's model and effort from the diff, with a floor on a diff that is not docs-only or tests-only (`security` and `correctness` on Opus at high effort, `correctness` at medium on a small change), runs at most two instances of an area, and calls `review-adjudicator` once when findings need a second opinion. A manifest's own model and effort are where a run starts, and what `bugs-hunt` uses: the validator's is Sonnet at medium.

The reviewers read the project's own `.claude/project.env` and `docs/`: that is where a project changes what they enforce.

`pr-ci-review` carries `allowed-tools` grants for git and GitHub CLI reads, and it reads untrusted PR text. Run it only under a locked CI configuration like the template's `claude-code-review.yml`, whose managed settings refuse the calls those grants would otherwise let through, never in a session that holds your credentials.

`review-retro` grants `git`, `gh` and file edits without a prompt, and it reads pull-request text. Only a person can start it (`disable-model-invocation`): run it on a repository whose pull requests you trust, or read what it is about to do.
