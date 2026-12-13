# Skill catalog

Each skill is a `<name>/SKILL.md`. Claude sees only the one-line description at session start
and loads the full skill when it is relevant. This catalog says **when** each fires and **how**
to invoke it.

This template ships only the skills bound to its own machinery: the project profile, the hooks, the review pipeline and the agent docs. General engineering skills come from a plugin, see [The `pocock` plugin](#the-pocock-plugin).

**Invoke legend**
- **Auto or `/name`**: Claude triggers on the cue described; you can also run `/name` yourself.
- **Manual only**: you invoke it; Claude never auto-triggers (`disable-model-invocation: true`).

## Setup: fit the template to a project

| Skill | When to use | Invoke |
| :---- | :---------- | :----- |
| `adapt-to-project` | Right after copying the template into a repo, or when the project grows a new area. Surveys the codebase, fills `.claude/project.env`, `AGENTS.md`, the conventions docs and their rule loaders, the architecture/security/glossary docs, then prunes skills and agents the project can't use. Re-runnable. | Manual only (`/adapt-to-project`) |

## CI review

| Skill | When to use | Invoke |
| :---- | :---------- | :----- |
| `review-retro` | Mine past automated-review runs for recurring failures and propose fixes to the review setup as one PR. Needs CI-produced run history. The review itself is the `review` plugin's `pr-ci-review`. | Manual only (`/review-retro`) |

## Agent config

| Skill | When to use | Invoke |
| :---- | :---------- | :----- |
| `writing-for-agents` | Create or edit a skill, an agent, `AGENTS.md`, or `CLAUDE.md` well: context pointers, information hierarchy, leading words, invocation mechanics, and this repo's house rules. | Auto or `/writing-for-agents` |
| `ci-and-agent-config` | Editing `.github/workflows/`, a hook in `tools/hooks-rs`, `.claude/settings.json` or a shell script: the parser cases, the macOS against ubuntu gotchas and the live-run rule. | Auto or `/ci-and-agent-config` |

## Worker sessions

| Skill | When to use | Invoke |
| :---- | :---------- | :----- |
| `lead` | Run a session that leads worker sessions: authority, launching and briefing, grants, verify for a worker, the pre-push audit, review threads, reporting green and the post-merge steps. | Manual only (`/lead`) |

## The `core` plugin

These ship from [`plugins/core`](../../plugins/core/README.md); install it once, see [Plugins](../README.md#6-plugins).

| Skill | When to use | Invoke |
| :---- | :---------- | :----- |
| `pr-description` | Draft or rewrite a PR title and body (Goal, What changed, Done, then Merge danger with the closing line after it and the Proof line last), then create or update the draft PR via `gh`. Other skills call it when they open PRs. | Auto or `/pr-description` |
| `file-ticket` | File one issue or several: search by anchor first, give each candidate a verdict (duplicate, fold, drop, new), group by PR, write Goal, Why and Done when, then read it back. | Auto or `/file-ticket` |
| `address-review-comments` | Triage, decide, challenge, and implement a PR's open review threads end to end, replying as you go, with a human in the loop. | Auto or `/address-review-comments` |
| `resolve-merge-conflicts` | A merge, pull, rebase or cherry-pick stopped on a conflict, or a PR conflicts with its base. | Auto or `/resolve-merge-conflicts` |

`pr-description` and `file-ticket` read `TRACKER_ISSUE_PREFIX` from `.env`.

## The `review` plugin

These ship from [`plugins/review`](../../plugins/review/README.md). Its `pr-ci-review` is run by CI only.

| Skill | When to use | Invoke |
| :---- | :---------- | :----- |
| `bugs-hunt` | Hunt for bugs in one area of trunk code, up to 1,500 lines: four reviewers and the validator, then at most 5 issues through `file-ticket`. Needs the `core` plugin. | Manual only (`/bugs-hunt`) |

## The `pocock` plugin

Chosen skills from [mattpocock/skills](https://github.com/mattpocock/skills) (MIT). They are not vendored here: the marketplace entry fetches them from that repository at one pinned commit.

```bash
claude plugin install pocock@claude-code-config --marketplace AlexisBalayre/claude-code-config --scope project
```

| Skill | When to use | Invoke |
| :---- | :---------- | :----- |
| `diagnosing-bugs` | A hard bug or a performance regression: build a failing loop first, then find the cause. | Auto or `/diagnosing-bugs` |
| `tdd` | Build a feature or fix a bug test-first. | Auto or `/tdd` |
| `prototype` | Answer a design question with throwaway code. | Auto or `/prototype` |
| `codebase-design` | Design a module's interface or place a seam: the shared vocabulary. | Auto or `/codebase-design` |
| `domain-modeling` | Settle a term, write the glossary or record an ADR. | Auto or `/domain-modeling` |
| `wizard` | Write a bash script that walks a human through steps only they can do. | Auto or `/wizard` |
| `grilling` | Stress-test a plan or a decision by being questioned on it. | Auto or `/grilling` |
| `grill-me` | Start a `grilling` session yourself. | Manual only (`/grill-me`) |
| `improve-codebase-architecture` | Scan for modules to deepen, read the report, then work through one. | Manual only (`/improve-codebase-architecture`) |
| `retro` | After a session, propose changes to the agent's environment. | Manual only (`/retro`) |
| `handoff` | Write the document a fresh session continues from. | Manual only (`/handoff`) |

**What it leaves out:** every other upstream skill, among them its setup skill, its ticket and spec flow, `pr`, `code-review`, `writing-for-agents` and `research`. A skill is in only if nothing here already does the job and it works without the upstream setup skill ([ADR 0002](../../docs/adr/0002-offer-third-party-skills-pinned-to-a-commit.md)).

**Updates:** new upstream versions arrive only when the `sha` in the `pocock` entry of `.claude-plugin/marketplace.json` is moved.

In a repo built from this template:

- **Domain language.** These skills read and write a `GLOSSARY.md` at the root. Here the vocabulary lives in `docs/glossary.md` and decisions in `docs/adr/`: say so in `AGENTS.md`, or the skills start a second glossary.
- **`retro` calls `writing-for-agents`**, which the template keeps in `.claude/skills/`. A repo that installs only the plugins has no copy of it.
- **The full `mattpocock-skills` plugin** holds these skills too: uninstall it.
