# Skill catalog

Each skill is a `<name>/SKILL.md`. Claude sees only the one-line description at session start
and loads the full skill when it is relevant. This catalog says **when** each fires and **how**
to invoke it.

This template ships only the skills bound to its own machinery: the project profile, the hooks, the review pipeline and the agent docs. General engineering skills come from a plugin, see [Companion plugin](#companion-plugin).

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

## The `review` plugin

These ship from [`plugins/review`](../../plugins/review/README.md). Its `pr-ci-review` is run by CI only.

| Skill | When to use | Invoke |
| :---- | :---------- | :----- |
| `bugs-hunt` | Hunt for bugs in one area of trunk code, up to 1,500 lines: four reviewers and the validator, then at most 5 issues through `file-ticket`. Needs the `core` plugin. | Manual only (`/bugs-hunt`) |

## Companion plugin

Planning, TDD, debugging, grilling, domain modeling, research, prototyping and handoff skills are not vendored here. Install [mattpocock/skills](https://github.com/mattpocock/skills), which ships them as a self-updating plugin:

```bash
claude plugin install mattpocock-skills@claude-plugins-official
```

Two things differ from the plugin's defaults in a repo built from this template:

- **Domain language.** The plugin's skills look for a `CONTEXT.md`. Here the vocabulary lives in `docs/glossary.md` and decisions in `docs/adr/`; tell the plugin's setup skill to use those paths.
- **Tracker.** `pr-description` and `file-ticket` read `TRACKER_ISSUE_PREFIX` from `.env`. The plugin keeps its own tracker setting; point both at the same project.
