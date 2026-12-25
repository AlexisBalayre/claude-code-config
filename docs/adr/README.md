# Architecture Decision Records

An ADR records a decision that is **hard to reverse**, **surprising without context**, and
**the result of a real trade-off**. If a choice is none of those, it does not need an ADR.

ADRs are append-only. To change a past decision, write a new ADR that supersedes the old one
(link both ways); never rewrite history.

## Naming

`NNNN-short-kebab-title.md`, e.g. `0001-use-postgres-for-primary-store.md`. Numbers are sequential and
never reused: a new one takes the next free number. A copy of the template made before
[0007](0007-set-a-project-up-from-the-installed-plugins.md) holds the template's own ADRs too.

## Template

```markdown
# NNNN. Title

- Status: proposed | accepted | superseded by [NNNN](NNNN-...md)
- Date: YYYY-MM-DD

## Context
What forces are at play? What makes this hard to reverse?

## Decision
What we chose, stated plainly.

## Consequences
What becomes easier, what becomes harder, what we are now committed to.

## Alternatives considered
The genuine options we rejected, and why.
```

Open an ADR when a decision clears the three-part bar above; the `mattpocock-skills` plugin's `domain-modeling` skill offers to when installed.
