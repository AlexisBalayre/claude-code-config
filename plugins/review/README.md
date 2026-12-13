# review

The multi-agent pull-request review of the claude-code-config template.

Install: `claude plugin install review@claude-code-config --marketplace AlexisBalayre/claude-code-config --scope project`. The skill runs as `/review:pr-ci-review` and dispatches the reviewers by their namespaced names, `review:review-correctness` and so on: a bare agent name does not resolve from a plugin.

| Component | Use |
| --- | --- |
| `pr-ci-review` | The orchestrator a CI workflow runs: sizes the review, spawns the reviewers, validates and consolidates |
| `review-correctness`, `review-perf`, `review-qa`, `review-quality`, `review-requirements`, `review-security`, `review-simplicity` | The reviewers |
| `review-validator` | Refutes findings that do not hold against the code |
| `bugs-hunt` | Run by hand: points four reviewers and the validator at one area of trunk code and files what holds, through `core:file-ticket` (install `core` too) |

The reviewers read the project's own `.claude/project.env` and `docs/`: that is where a project changes what they enforce.

`pr-ci-review` carries `allowed-tools` grants for git and GitHub CLI reads, and it reads untrusted PR text. Run it only under a locked CI configuration like the template's `claude-code-review.yml`, whose managed settings refuse the calls those grants would otherwise let through, never in a session that holds your credentials. `review-retro`, which tunes this template's own pipeline, is not in the plugin.
