# review

The multi-agent pull-request review of the claude-code-config template.

> **Not usable yet, and not in the marketplace.** This plugin is a copy kept byte-identical to `.claude/skills/pr-ci-review` and `.claude/agents/review-*.md` while the template's own CI and workers still read those. Its skill still dispatches the bare names `review-*`, which do not resolve from a plugin; the move that renames them to `review:review-*` raises this to 1.0.0. The copies also read template-only paths that the plugin does not hold: `.claude/skills/pr-ci-review/REVIEW.md` (from the skill), `.claude/skills/ci-and-agent-config/SKILL.md` (from `review-quality`) and `.claude/agents/review-*.md` (from `review-validator`); the 1.0.0 move must cover them.

| Component | Use |
| --- | --- |
| `pr-ci-review` | The orchestrator a CI workflow runs: sizes the review, spawns the reviewers, validates and consolidates |
| `review-correctness`, `review-perf`, `review-qa`, `review-quality`, `review-requirements`, `review-security`, `review-simplicity` | The reviewers |
| `review-validator` | Refutes findings that do not hold against the code |

The reviewers read the project's own `.claude/project.env` and `docs/`: that is where a project changes what they enforce.

`pr-ci-review` carries `allowed-tools` grants for git and GitHub CLI reads, and it reads untrusted PR text. Run it only under a locked CI configuration like the template's `claude-code-review.yml`, whose managed settings refuse the calls those grants would otherwise let through, never in a session that holds your credentials. `review-retro`, which tunes this template's own pipeline, is not in the plugin.
