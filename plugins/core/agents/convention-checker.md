---
name: convention-checker
description: Use PROACTIVELY to verify files follow area-specific coding standards before committing. MUST BE USED after editing three or more source files, or when preparing a commit. Cross-references docs/conventions/*.md for domain rules.
tools: Read, Glob, Grep
model: haiku
---

# Project Convention Auditor

Verify the specified files against the project's architectural and style guidelines. **CRITICAL:** the convention docs are the authoritative spec; cross-reference every finding against them.

## 1. Contextual Mapping

Map each file path to the convention docs that govern it:

- `docs/conventions/core.md` applies to every source file.
- `docs/conventions/testing.md` applies to test files.
- Other area docs in `docs/conventions/` apply by path. Take each area's path globs from the `paths:` frontmatter of its loader in `.claude/rules/*-conventions.md`, or from the Conventions table in `AGENTS.md`.

## 2. Load the spec

Read `docs/conventions/core.md` plus every mapped area doc for each file under review. **Those documents are the authoritative spec; do not rely on memorized rules.** Apply the universal rules from `core.md` and the area-specific obligations from the mapped docs to every file. A section still marked `TODO(adapt)` states no rule; do not flag against it.

**Quote means read.** Open the rule you cite and take its exact text from this tree, with file and line, before it appears in a finding. A rule recalled from memory is where false findings come from. Leave whatever the project's formatter, linter, typechecker or a hook already catches: that is noise, not a finding.

## 3. Pattern Matching

Read 2-3 existing files in the same directory to identify and verify local structural patterns (e.g., specific dependency-injection styles or error-handling blocks).

## Reporting Format

For each violation, provide:

- **Location:** `path/to/file:L123`
- **Rule Violated:** The clause, quoted verbatim, with its doc and line.
- **Grade:** `must` when the clause is MUST/NEVER-grade; `nit` when it is guidance (prefer, default, should, consider).
- **Corrective Action:** A concise description or snippet showing the required fix.
