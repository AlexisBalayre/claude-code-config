<!-- House style: the pr-description skill.
     Title: <type>(<scope>): <summary> (<id>)   80 chars max, no trailing period.
     The ticket id is optional: a PR with no ticket has none. -->

## Goal

<!-- One line: what this PR delivers. The Why stays on the ticket.
     What the merge does to the ticket goes after Merge danger, on its own line (see there). -->

## What changed

<!-- Up to 5 bullets or a table, plus the updated mermaid diagram when a flow changed. -->

## Done

<!-- The ticket's Done-when items, each ticked with its evidence after a colon or a spaced hyphen:
     a test name, a screenshot, a link or a figure.
     An item this PR does not finish stays unticked, and the closing line says Part of. -->

- [ ]

## Merge danger

<!-- One line: the door (one-way or two-way) and the blast radius, or "None".
     A schema or migration change: one line per migration, what it adds and the
     backwards-compat verdict. A destructive migration is a one-way door.
     Then a blank line and, on its own line with no period, what the merge does to the ticket
     (in the description only, never in a comment):
     Closes #N     the merge finishes the ticket.
     Part of #N    the ticket stays open after the merge.
     Refs #N       the PR only mentions the ticket.
     No issue      the PR has no ticket.
     With TRACKER_ID_PATTERN set, a tracker ticket's id replaces #N, with no #.
     Then a blank line and, last, the proof:
     Proof: <test|check|removal>: <evidence>
     test: a test that fails without the fix. check: a manual or browser check, required for
     any visible change. removal: a pure-removal chore, green tests plus a search.
     From 400 production lines, a line `Size: <why it cannot split>` goes before the closing line.
     `claude-hooks ready-check --body-file <file> --branch <b>` checks the layout and the size
     (a Size line anywhere in the body counts). -->
