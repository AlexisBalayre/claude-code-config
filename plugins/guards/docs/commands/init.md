# init

```
claude-hooks init [--sandbox | --check]
```

Creates the project files no plugin can hold. Run it from the root of a git repository. A file that is already there is kept, so a rerun is safe.

## What it creates

- `.claude/project.env`, `AGENTS.md`, `docs/conventions/core.md` and `testing.md`, when missing.
- The line `@AGENTS.md` in `CLAUDE.md`, unless `AGENTS.md` links to it or `CLAUDE.md` already imports it. It goes at the top, below any frontmatter, and the file is rewritten by a rename, which keeps its mode and breaks a hard link to it; a read-only file is left, and `init` exits 1. An import counts when `@AGENTS.md` or `@./AGENTS.md` is a word of a line that starts with a letter, `@`, `- @` or `* @`, above the first line holding a backtick, `<`, `[`, `~~~` or a lone carriage return. Anything else gets the line, and a second import is harmless.
- The lines `.claude/bin/` and `.worktrees/` in `.gitignore`.
- `.claude/rules/<area>-conventions.md`, a link to each of the two docs that lists `paths:`.

It fails when git ignores one of them, since it would reach no commit.

It names a doc that gets no rule link because it lists no `paths:` block list. It also exits 1, after its other steps, for a `.gitignore` that is a link or not a file, which git does not read, and when `check-agent-config` refuses the rule of either doc: anything but the expected link, or a rule for a doc with no `paths:`.

## `.claude/settings.json`

`init` never writes it. When it lacks entries, the whole file with them added is printed on stdout, and nothing else is: whoever runs `init` writes that text, and accepts the change. Nothing on stdout means nothing is missing. The user's text is kept as written, with entries added.

Never redirect onto the file itself (`init > .claude/settings.json`): the shell empties it before `init` reads it. Redirect to another file, then move that one only if it is not empty: empty means nothing is missing, or `init` failed.

- The `permissions.deny` rules are always asked for.
- `--sandbox` also asks for the `sandbox` block. It denies writes to `.git`, so a session in the main checkout can no longer commit, add a worktree or run `verify`: leave it out where a [lead and its workers](lead.md) run there. Without it, the `Edit(/.git)` deny rules still feed the sandbox's write denies, so where the sandbox is on for another reason a sandboxed commit can fail.
- A value that differs from the one asked for stays, and is named on stderr.
- A file that is not a JSON object, a list or object of another type, or a repeated key exits 1.

One deny rule covers the settings files themselves, so a session that has these rules cannot write a missing one back: add it by hand.

## Printed lines

In the main checkout, stderr ends with the `lead` and `workers` shell functions for your startup file, and the `claudeMdExcludes` line for `.claude/settings.local.json`. `init` writes neither.

## `--check`

Writes nothing. Exits 1 and names a `.gitignore` git does not read, and each missing file, line, import it cannot be sure of, rule link, deny rule, or the table under `## Conventions` in `AGENTS.md`. The sandbox block is not checked.
