# review

The multi-agent pull-request review of the claude-code-config template.

> **Not usable yet.** This plugin is a copy kept byte-identical to `.claude/skills/pr-ci-review`, `.claude/skills/review-retro` and `.claude/agents/review-*.md` while the template's own CI and workers still read those. Its skill still dispatches the bare names `review-*`, which do not resolve from a plugin; the move that renames them to `review:review-*` raises this to 1.0.0.

| Component | Use |
| --- | --- |
| `pr-ci-review` | The orchestrator a CI workflow runs: sizes the review, spawns the reviewers, validates and consolidates |
| `review-retro` | Mine past review runs and propose fixes to the review setup |
| `review-correctness`, `review-perf`, `review-qa`, `review-quality`, `review-requirements`, `review-security`, `review-simplicity` | The reviewers |
| `review-validator` | Refutes findings that do not hold against the code |

The reviewers read the project's own `.claude/project.env` and `docs/`: that is where a project changes what they enforce.
