# init

```
claude-hooks init [--sandbox | --check]
```

Creates the project files no plugin can hold. Run it from the root of a git repository. A file that is already there is kept, so a rerun is safe.

## What it creates

- `.claude/project.env`, `AGENTS.md`, `docs/conventions/core.md` and `testing.md`, when missing.
- The line `@AGENTS.md` in `CLAUDE.md`, unless `AGENTS.md` links to it or `CLAUDE.md` already imports it: `@AGENTS.md` or `@./AGENTS.md` as a word of its own, outside code fences, code spans and HTML comments. Where a line added at the end would not be read, after an unclosed fence or comment, it adds none.
- The lines `.claude/bin/` and `.worktrees/` in `.gitignore`.
- `.claude/rules/<area>-conventions.md`, a link to each of the two docs that lists `paths:`.

It fails when git ignores one of them, since it would reach no commit.

It names a doc that gets no rule link because it lists no `paths:` block list. It also exits 1, after its other steps, for a `.gitignore` that is a link or not a file, which git does not read, for an import it cannot add, and when `check-agent-config` refuses the rule of either doc: anything but the expected link, or a rule for a doc with no `paths:`.

## `.claude/settings.json`

`init` never writes it. When it lacks entries, the whole file with them added is printed on stdout, and nothing else is: whoever runs `init` writes that text, and accepts the change. Nothing on stdout means nothing is missing. The user's text is kept as written, with entries added.

Never redirect onto the file itself (`init > .claude/settings.json`): the shell empties it before `init` reads it. Redirect to another file, then move that one.

- The `permissions.deny` rules are always asked for.
- `--sandbox` also asks for the `sandbox` block. It denies writes to `.git`, so a session in the main checkout can no longer commit, add a worktree or run `verify`: leave it out where a [lead and its workers](lead.md) run there.
- A value that differs from the one asked for stays, and is named on stderr.
- A file that is not a JSON object, a list or object of another type, or a repeated key exits 1.

One deny rule covers the settings files themselves, so a session that has these rules cannot write a missing one back: add it by hand.

## Printed lines

In the main checkout, stderr ends with the `lead` and `workers` shell functions for your startup file, and the `claudeMdExcludes` line for `.claude/settings.local.json`. `init` writes neither.

## `--check`

Writes nothing. Exits 1 and names a `.gitignore` git does not read, and each missing file, line, rule link, deny rule, or the table under `## Conventions` in `AGENTS.md`. The sandbox block is not checked.
