# Agent catalog

Subagents run in their own context window and return only a summary, so deep analysis never
bloats the main conversation.

## Proactive agents

Claude dispatches these automatically when the trigger matches (each is described "Use
PROACTIVELY"); you can also force one, e.g. "run core:security-reviewer on these changes".
They are read-only (no edits) and ship in the [`core` plugin](../../plugins/core/README.md).

| Agent | When to use | Model · tools |
| :---- | :---------- | :------------ |
| `core:convention-checker` | Before a commit, or after editing ≥3 source files. Fast audit against `docs/conventions/*`. | Haiku · Read/Glob/Grep |
| `core:migration-reviewer` | After editing a schema definition or a migration (any ORM or migration tool), before committing. Checks the project's database conventions, backwards compatibility (expand/contract), locking, backfills, reversibility, and index safety. | Sonnet · Read/Glob/Grep |
| `core:security-reviewer` | After editing auth, API endpoints or handlers, socket handlers, forms, or secret handling. Checks injection, broken access control, secrets exposure, OWASP Top 10 against `docs/explanation/security-model.md`. | Opus · Read/Glob/Grep/Bash |
| `core:architecture-explainer` | A why/how question about component boundaries, data flow, or cross-component interactions. Answers grounded in `docs/reference/architecture.md`, `docs/explanation/`, `docs/adr/`, and code, never invented. | Sonnet · Read/Glob/Grep |

## Dispatched agents

These are workers for a specific skill, prompt or hook, not proactive triggers.
`comment-pruner` is dispatched by the `comment-pruner` Stop hook. The `review-*` family (7 reviewers
and a validator) is the [`review` plugin](../../plugins/review/README.md): the `review:pr-ci-review`
skill spawns it (relevance-gated, model-tiered) as `review:review-<area>`, and a worker session
spawns it in full before its first push ([worker prompt](../../plugins/guards/worker/worker-prompt.md)); a worker
loads it from the main checkout with `--plugin-dir`.

| Agent | What it does | Model · tools |
| :---- | :----------- | :------------ |
| `comment-pruner` | Prunes low-value comments added in the current session, delete-when-uncertain, with a hard floor for tooling directives in any language (`@ts-expect-error`, `# noqa`, `//nolint`, `#[allow(...)]`, …). The one agent here that edits. Also usable manually for a repo-wide sweep. | Sonnet · Read/Edit/Grep/Glob/Bash |

**Tuning:** `tools` is the minimum each needs; `model` is matched to the work (Haiku = fast/cheap,
Sonnet = balanced, Opus = deep reasoning). To add an agent, see [`.claude/README.md`](../README.md)
("New agent").
