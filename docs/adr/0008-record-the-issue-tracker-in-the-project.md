# 0008. Record the issue tracker in the project

- Status: accepted
- Date: 2026-12-28

## Context

The plugins assumed GitHub Issues, with placeholder tool names for another tracker and a per-person ticket prefix in `.env`. The hooks and the skills must agree on the tracker, for every clone and every worker. The record is read by installed plugins and by the pinned binary, so moving it later breaks each project that wrote one.

## Decision

A project records its tracker once, in two committed files:

- `TRACKER_ID_PATTERN` in `.claude/project.env`: a regex that a whole ticket id matches. Empty means GitHub Issues. The hooks read it, and the skills decide by it.
- `docs/agents/issue-tracker.md`, the file Matt Pocock's skills use: how to search, read, create, edit and comment, the id format, and who closes a ticket after a merge.

Setup writes both, the file first. Pull requests stay on GitHub. `TRACKER_ISSUE_PREFIX` is retired.

## Consequences

- A tracker needs no code, since the file holds its tools or commands, except for the CI review: it reads that tracker's tickets through the project's own `REVIEW_TICKET_SCRIPT`.
- A project that set only the prefix, or only `WORKER_TRACKER_TOOL`, gets GitHub steps from the skills until it reruns setup. With the tool alone, the hooks already treat the tracker as recorded.
- A pattern set by hand without the file stops the skills, and launches a worker whose prompt names a file that is not there.
- A worker takes only an id that is a number or `<key>-<number>`.

## Alternatives considered

- The paragraph in `AGENTS.md`: a second record beside the file Matt Pocock's skills already read.
- The pattern inside the paragraph: the hooks would parse prose.
- The skills deciding by the file's existence: the file can describe GitHub.
- The prefix in `.env`: per person, so clones and workers could disagree, and it says nothing about how to use the tracker.
