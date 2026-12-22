# Claude Code practices

The practices this template is built on: what to do, why, and where the template applies it. Each one came from running Claude Code on a real codebase, often with several sessions in parallel. Limits and flag names belong to Claude Code and move between versions, so check them again after an upgrade.

A row with a path is enforced or wired by this template. A row without one is a habit to keep.

## Choose the setup

| Practice | Why | Where |
| --- | --- | --- |
| Default to one session. | Each parallel agent pays its own start-up context and its own coordination turns. Parallel work costs more tokens for the same tasks, so it must buy wall-clock time you need. | |
| Grow in steps: one session, then subagents, then two or three sessions, then a lead session. | Add a lead only when relaying between sessions is the bottleneck. | |
| Delegate reads to subagents, keep decisions and writes in the main session. | A subagent's file dumps stay out of the main context; only its conclusion comes back. A write needs one owner. | `plugins/*/agents/` |
| One worktree per editing agent, created by command. | Two agents in one checkout overwrite each other. The remove command keeps a worktree that still holds unpushed work. | `claude-hooks worktree-create`, `claude-hooks worktree-remove` |
| One agent per package or area at a time. | Sibling PRs in one area conflict and force repeated merges of the trunk. | |
| A lead session routes, asks and merges. It is not a quality gate. | A lead that followed the work is not independent of it. The automated review judges. | `docs/workflow.md` |
| Run workers on a smaller model that asks a stronger subagent for the hard calls, and cap the pool. | Most of the work is well specified, and a subagent call is cheaper than running the whole worker on the largest model. A pool past what you can review only queues PRs. | `WORKER_MODEL`, the worker prompt, `WORKER_CAP` |
| One plan approval covers the build, never a merge, a delete or a refused call. | Asking at every push stalls the work. The irreversible steps still need a word each time. | `lead` skill, `claude-hooks grant` |

## Instructions and precedence

| Practice | Why | Where |
| --- | --- | --- |
| State a precedence ladder, with hooks as the mechanical layer under it. | Agents meet conflicting instructions daily. A fixed order ends the guessing, and a blocked command goes to the user as is. | `AGENTS.md` §Precedence |
| Keep `AGENTS.md` tool-neutral; `CLAUDE.md` imports it and adds Claude-only lines. | Claude Code reads `AGENTS.md` only when no `CLAUDE.md` exists. Imports resolve four hops deep at most. | `CLAUDE.md` |
| Core rule: read 2-3 similar files and match them. | Matching neighbours gives more consistency than a style guide, for the price of a few reads. | `AGENTS.md` §Role |
| Comments carry only a non-obvious WHY; audit every discretionary construct. | Agents over-comment and over-abstract by default. The audit makes each helper, option or defensive branch earn its place. | `docs/conventions/core.md` |
| Conventions are path-scoped rules, symlinked, never `@import`ed. | An `@import` in a rule file loads every doc into every session. A symlink loads one doc on the first touch of its area. | `.claude/rules/`, `claude-hooks check-agent-config` |
| Convention docs hold obligations only. | Tutorials and system description cost tokens on every load. No line tells the model to Read a doc: the rule already injected it. | `docs/conventions/` |
| Hard rules live in hooks, not in prose. | Prose rules are broken under load. A rule broken twice moves into a hook. | `tools/hooks-rs/` |
| Put each rule at the strongest layer that can hold it. | A rule a script can check becomes a hook. One that needs judgement becomes a convention loaded by path. A preference becomes a dated memory with its reason. | `tools/hooks-rs/`, `docs/conventions/` |
| Keep skills short and router-style. | Keep `SKILL.md` under 500 lines and move detail to sibling files. Descriptions are capped (1,536 characters) and load into every session; `disable-model-invocation: true` keeps a user-only skill's description out. | `plugins/*/skills/` |
| Write prompts as goal, constraint, check. | State the goal, the constraint and how to verify it; name the files; ask for the smallest diff. | `house-writing-rules` skill |

## Context

| Practice | Why | Where |
| --- | --- | --- |
| Measure the start-up floor with `/context`. | Tool definitions, skill descriptions and memory load before any work, and every later turn re-reads them. Measure again after each Claude Code upgrade. | |
| Launch unattended or worker sessions slim. | `--strict-mcp-config` with only the servers the task needs, `--disallowedTools` for unused tools, and skills the session never uses switched off. | |
| Put a worker's standing prompt in `--append-system-prompt-file`. | A system prompt survives compaction; a first chat message does not. | |
| Read files with the Read tool, not `cat` or `sed`. | Shell reads fire no path rule, so the area's conventions never load. MCP results fire none either. | `CLAUDE.md` |
| Warn on oversized tool results. | One large log stays in context for the rest of the session. The hook names a cheaper call. | `claude-hooks tool-result-size` |
| Batch independent reads in one message. | Each turn re-reads the whole context: three parallel reads cost one re-read, three sequential reads cost three. | |
| Start each session with its cwd inside its worktree. | A session whose cwd sits outside its worktree can load the same rule twice. | |

## Tokens and usage

| Practice | Why | Where |
| --- | --- | --- |
| Know the cost shape: cache reads dominate. | Every turn re-reads the context from cache, so the price of a session follows context size times turn count far more than output. | |
| Keep calls small. | Cost grows faster than context size. A session held near its limit costs several times one kept lean. | |
| Don't change model, effort or MCP servers mid-session. | Each change breaks the prompt cache and the next turn pays a full rewrite. Set them at launch. | |
| Pick the model by task size. | Small, well-specified changes run fine on a smaller model at high effort. Keep the largest model for design and hard debugging. | |
| No acknowledgements between agents; batch questions. | Every message to an agent wakes it and re-reads its whole context. | |
| Ask the user short multiple-choice questions with a recommended answer. | A question that can be answered with one choice takes one turn, not a thread. | |
| Measure where the usage goes before cutting it. | Local transcripts show the split by session, model and cache reads. In a lead-and-workers setup, the main sessions far outweigh their subagents, and a lead held on the largest model near its context limit is often the biggest single item. | `claude-hooks cost-retro` |
| Keep transcripts long enough to measure. | Claude Code deletes them after 30 days by default. Set `cleanupPeriodDays` higher in your user settings; 365 keeps a year, and any secret a session read for as long. | |
| Put a cost cap in the plan of every paid run. | Launch each run once, resume it rather than restart, and try it small before the full size. | |
| Weigh cost, quality and latency together when picking a model or a route. | A pick on quality alone can cost several times as much for no gain. | |
| Turn prompt suggestions off in agent sessions. | They cost tokens on every turn and nobody reads them. | |
| Put a budget cap on every unattended call. | `claude -p` with `--max-budget-usd` bounds a job that loops. | |
| Move polling out of the model. | A shell loop or scheduler job watches CI for free; a model turn that polls re-reads the context each time. | |
| Watch the usage window before launching parallel work. | Many sessions drain a weekly limit in days. | |

## Compaction and memory

| Practice | Why | Where |
| --- | --- | --- |
| Cap the context early. | Compacting sooner keeps every call cheap. `CLAUDE_CODE_AUTO_COMPACT_WINDOW` sets the threshold for a session. | |
| Re-inject live state after compaction. | The summary can be stale. A `SessionStart` hook on `compact` prints cwd, branch, worktrees and open PRs. Output from a `PreCompact` hook does not reach the summary. | `claude-hooks post-compact-state` |
| A new task gets a new session. | A long session compacts repeatedly, and each compaction costs a round of re-orientation. `/compact` is the tool inside a task. | |
| Restart a long-running lead from a handoff instead of compacting it all day. | A lead compacted many times a day loses state at each pass and runs every call near its limit. A fresh lead that reads a short handoff starts lean. | `claude-hooks lead`, `lead-handoff.md` |
| Keep state in handoff files with dated status lines. | Files survive what context does not. After a resume, read every sha and PR state again instead of trusting memory. | the companion plugin's `handoff` skill |
| Memory ranks lowest and is re-verified. | Machine-local notes go stale. A rule every session needs belongs in the repo. | `AGENTS.md` §Precedence |

## Hooks and permissions

| Practice | Why | Where |
| --- | --- | --- |
| Give every hook tests. | A hook that fails open is worse than none, because everyone trusts it. | `tools/hooks-rs/tests/`, `claude-hooks verify` |
| Know the hook semantics. | Exit 2 blocks. A `Stop` hook's exit-0 output never reaches the model, so an advisory `Stop` hook does nothing. Consecutive `Stop` blocks are capped, and each costs a turn. `"onFailure": "block"` makes a crash or timeout block. | `docs/explanation/claude-directory.md` |
| Treat permission rules as text matches, not a boundary. | A deny rule matches the raw command text, and a quoted or reordered flag walks past it. Hooks parse the command and fail closed; the sandbox and token scopes are the real boundary. | `claude-hooks git-safety` |
| Ask on merges, token reads and first pushes. | An allow rule broad enough to be useful also allows the irreversible call. | `claude-hooks push-gate`, `permissions.ask` |
| Sandbox unattended sessions; refuse instead of prompting. | Nobody answers a prompt in an unattended session. | |
| A block goes to the user. | Rewording a command past a refusal defeats the guard. | `AGENTS.md` §Precedence |
| Guard the irreversible steps, measure the rest. | A deny list is never complete. Protect merge, delete, secrets and production; replay transcripts to see which blocks were noise. | `claude-hooks rule-audit` |
| Settings belong to the user. | An agent never edits settings to unblock itself. Review `settings.local.json` now and then: a "don't ask again" given in one worktree applies in all of them. | `permissions.deny` |

## Review automation

| Practice | Why | Where |
| --- | --- | --- |
| Split the review by privilege. | Text in a PR can steer the model. The model job is read-only; separate jobs write. | `.github/workflows/claude-code-review.yml` |
| Area reviewers, then an adversarial validator. | Reviewers run only for the areas a diff touches, and the validator refutes findings before they are posted. | `plugins/*/agents/` |
| Minors never block. | A capped list of minors per round keeps the loop short. Each rides with another change, is declined, or is filed. | `pr-ci-review` skill |
| Don't pay for a review twice. | A push that leaves the reviewed diff unchanged keeps its verdict. | |
| Sweep the sibling sites. | A defect found at one call site often sits at the others. Check them before pushing the fix. | |
| Mark a PR ready at the first clean round. | Rounds run after the first round with no important finding cost a large share of review spend and rarely change the outcome. Don't push only for minors. | `REVIEW.md` |
| Disable background tasks in CI. | The action keeps the first result; background subagents leave it hollow. Set `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`. | |
| "Zero unresolved threads" proves nothing. | Findings without an anchor land in the review's summary comment, or in a review body when the comment could not be written. Read it. | |

## Verification gates

| Practice | Why | Where |
| --- | --- | --- |
| One verify command, a green stamp, a pre-push check. | An agent's "tests pass" is a claim. The stamp ties a green run to an exact tree. | `claude-hooks verify`, `claude-hooks pre-push` |
| A cap on heavy gates running at once across worktrees: `GATE_SLOTS`, one by default. | Parallel typechecks and test runs starve each other and fail in ways that look like flakes. | `claude-hooks gate-lock` |
| A size cap on PRs. | Large diffs get weak reviews, from people and from models. | `claude-hooks added-lines` |
| Name a proof before calling a PR ready. | A test that goes red without the fix, or a check run by hand. Checks that pass for the wrong reason are the common failure. | `pr-description` skill |
| Write the test first, and show that it can fail. | A test that cannot fail proves nothing, and missing or weak tests are a frequent important finding. Break the code on purpose, then check that the change applied and that the run reported a test count. | `docs/how-to/test-the-hooks-crate.md` |
| For larger work, plan before code: name what proves each Done-when item, and list the options rejected. | Approving the plan then approves the test seams, and a reviewer does not reopen a choice already made. | |
| Verify the merged tree. | Two green PRs can break the trunk together. Merge the trunk last, then verify. | |
| Never trust a piped exit code. | `cmd | tail` returns the status of `tail`. | |

## Shell gotchas

| Practice | Why |
| --- | --- |
| macOS has no `timeout`. | A script that calls it fails with exit 127. Use the script's own timer. |
| zsh is not bash. | No word-splitting of `$VAR`, arrays start at 1, a variable named `path` replaces `PATH`, and an unmatched glob is an error. |
| Keep scripts bash 3.2 and BSD compatible. | macOS ships bash 3.2, and its `sed` and `grep` lack GNU extensions such as `\b`. |
| `cd` does not carry reliably between calls. | Chain with `&&` or use `git -C`. A `;` chain keeps running in the wrong directory when the `cd` fails. |
| Quote heredocs. | An unquoted heredoc runs the backticks inside it. |
| Give every poll its own timeout. | A background poll with none runs until something kills it. |
| Read the clock in the same command that writes a timestamp. | A time taken in an earlier call is stale by the time it is written. |
