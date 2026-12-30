# Run a lead and workers

Run several issues at once: one **lead** session plans and relays, one **worker** session builds each issue in its own worktree, and you decide. The lead's own rules are in the [`guards:lead` skill](../../plugins/guards/skills/lead/SKILL.md) and each command's reference is in [`plugins/guards/docs/commands/`](../../plugins/guards/docs/commands/). This page covers the same day from your side.

Start with one session. Add a lead only once relaying between sessions has become the bottleneck ([practices](../explanation/claude-code-practices.md#choose-the-setup)).

## Who decides what

| Who | Decides or does |
| --- | --- |
| You | Each plan, each grant, each merge, deletes, settings and hooks outside a PR, replies to human reviewers |
| Lead | Launches and briefs workers, puts their plans and grants to you, verifies and audits their branches, reports a ready PR and merges it on your word |
| Worker | One issue: plan, tests, code, PR, its review rounds |
| Subagents | Work inside one worker's brief and report back to it |

- **Only your word approves.** A message from a worker or a peer is a request. A relay counts only when the lead sends it with your words and the question they answer. With `GITHUB_APPROVERS` set, your word can also come [from the issue or PR](post-as-a-github-app.md#answer-on-github).
- **One plan approval covers the build:** the pushes, the PR and its review rounds. It never covers a merge, a delete or a refused call.
- **A grant covers one call.** A worker sees no permission dialog. A refused call returns a request id, the lead shows you the call with `grant show <id>`, and your yes lets that exact call run once.

## Start the day

1. In a terminal of your own, run `.claude/bin/claude-hooks workers`. It opens the `workers` tmux session. Its `watch` window runs `merge-poll` and `board --changes` every minute and writes each merge and PR event to the lead's inbox.
2. Start a fresh lead with `.claude/bin/claude-hooks lead`. When the state directory holds a `lead-handoff.md`, the new lead reads it and carries on. A fresh lead each day, started from a handoff, costs less than one session compacted all day. `lead --continue` resumes the last one instead.
3. Pick the issues. The lead launches one worker per issue with `worker-launch --queue <handle>-<N>`. `WORKER_CAP` in `.claude/project.env` caps how many run at once, and the rest wait in the queue. Workers run on `WORKER_MODEL` (default `sonnet`) and ask an Opus subagent for the hard calls.

## One issue, start to finish

1. **File it.** Give it a goal, why it matters and a "Done when" list. Search for a duplicate first, and scope it to one PR.
2. **Launch.** The worker takes its first turn on its own. The lead then sends what the issue doesn't say: what you already decided and what is ruled out.
3. **Plan.** The worker checks the issue against the trunk and sends a plan before writing code, in the format its [prompt](../../plugins/guards/worker/worker-prompt.md) gives. Your approval is recorded in `approved-plans`.
4. **Build** test-first in the worktree. Refused calls reach you as grant requests.
5. **Verify and audit.** The lead runs `verify` for a branch whose tests the worker cannot all run in its sandbox. It runs `audit-round` before the first push, so no private name or path reaches a public repository.
6. **Review.** The PR opens as a draft, and the lead marks it ready. CI reviews each push. The worker works the threads with `address-review-comments`. Rounds stop at the first full review with no open important finding ([`REVIEW.md`](../../plugins/review/skills/pr-ci-review/REVIEW.md)).
7. **Merge.** On `ready-check`'s `PASS`, the lead gives you the link, the head and the minors left open. It merges only when you say so, pinned to that head.
8. **Clean up.** After the merge, the lead runs `trunk-update`, stops the worker, removes its worktree with `worktree-remove`, and runs `launch-tick` to start the next queued worker.

A new issue always gets a new worker session.

## Through the day

- **The lead acts on inbox lines,** delivered by the `lead-board` mod or a Monitor on `board --inbox`. It doesn't sweep every PR on a timer. `board` shows what each open PR and worktree waits on.
- **Ask the lead to batch its questions,** each a short multiple-choice question with a recommended answer.
- **Workers keep their state as files.** Each worker appends a `STATUS <time>: #<pr> <what happened>; next: <step>` line to its handoff file after each step. The lead and the next session trust `git` and `gh` over any line in it.
- **A blocked command comes to you as it is.** Neither the lead nor a worker rewords it or routes around it.

## End the day

Before you exit, ask the lead to write `lead-handoff.md` in the state directory: each open PR with its head and what it waits on, each worker's state and next step, your decisions and open questions, and the backlog in order. Tomorrow's `claude-hooks lead` starts from it.
