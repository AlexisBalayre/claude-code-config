---
paths:
  - "**/*.{ts,tsx,js,jsx,mjs,cjs,py,go,rs,java,kt,rb,php,cs,swift}"
---

# Core Conventions

Universal rules for every source file. Area docs in this folder inherit from here; they never relax these rules.

**Genre contract:** obligations only (rules, gotchas, decision rules, naming). System description lives in `docs/reference/`.

## Altitude / YAGNI

Build the smallest thing that meets the requirement. Prefer a deep module (simple surface, logic hidden) over several shallow ones; a module too thin to justify its file gets folded into its caller.

- **Inline by default.** No new file, helper, wrapper, param, option, interface, or generic with a single caller, unless a second caller exists today or a convention in this folder prescribes the construct. A one-call `formatX` helper or one-field `options` object is the bloat this targets.
- **No unreachable defensiveness.** No guard, `catch`, or fallback for a state the types or surrounding code already guarantee. Test: if you cannot write the input that reaches the branch, delete it. Real error handling at seams (I/O, external calls, user input) is exempt.
- **Delete when replacing.** No shims, no "removed" markers, no backwards-compat re-exports.

## Comments

Default to no inline comment. A comment explains **WHY** (invariant, unit, ordering, gotcha), never WHAT. A comment whose removal wouldn't confuse a future reader should not exist.

```
retries += 1  # increment the retry counter           (BAD: restates the code)
retries += 1  # 429s are transient, so retry first    (GOOD: explains the why)
```

**Seam-duplication test:** a call-site WHY comment that restates the callee's doc comment is a duplicate; the explanation lives at the seam. Before keeping a comment that explains another module's behaviour, read that module's docs; if they already say it, delete the call-site copy.

Doc comments (docstrings, JSDoc, `///`): an imperative one-line summary is the contract. Never paraphrase the symbol name or a parameter's type; no file-header banners, section dividers, changelog comments, or commented-out code.

Rust: `//!` opens a module with what it guards or does; `///` on an item states its contract and the reason for an unobvious choice. TypeScript: JSDoc on exported functions and types whose name does not carry the contract.

## Language and types

- Rust: the toolchain `rust-toolchain.toml` pins, clippy clean with warnings as errors. A new crate needs a reason the standard library cannot meet: the binary is fetched and run on adopters' machines. Arguments are parsed by hand.
- TypeScript: `strict`; data from outside (model output, GitHub payloads) is parsed with a `zod` schema, not asserted. No `any` without a comment saying why.
- Workflow shell: values from `github` or `inputs` reach a script through `env`, never by interpolation into it. An action is pinned by commit sha.

## Errors

- A hook that refuses calls `common::block`, which exits 2: Claude Code reads that as a block. A guard that cannot read its input or decide fails closed.
- A subcommand prints `<name>: <reason>` on stderr and exits non-zero; its doc in `plugins/guards/docs/commands/`, where it has one, says what each status means. No custom error types.
- A refusal names what was refused and what to do instead.
- Read a repository a worker can write through `pinned::git()` or `Pinned`, and write files a worker could have replaced with the helpers that do not follow a link (`common::write_nofollow`, `nofollow`).

## Logging

- Never log secrets or PII (passwords, tokens, cookies, emails, names). Identify actors by opaque IDs.
- No logger: a program writes its answer to stdout and its refusals and warnings to stderr. Hook output reaches a model, so keep it to what the reader can act on.

## Structure

- **No hardcoded values**: a project's ports, URLs, timeouts, commands and limits are keys of `.claude/project.env`, documented there, not literals.
- `claude-hooks`: one module per subcommand in `tools/hooks-rs/src/`, dispatched in `main.rs`; what two modules need goes in `common.rs` or a module named for it. Give a new subcommand a doc at `plugins/guards/docs/commands/<name>.md`; some older ones have none.
- `tools/review/src/`: `*.utils.ts` is pure logic, `*.script.ts` is the argv, environment and `gh` shell around it, `*.schemas.ts` holds the `zod` contracts.

## Naming

- Rust files and identifiers follow rustfmt and clippy.
- TypeScript: `kebab-case.<role>.ts` files, `camelCase` identifiers, `PascalCase` types.
- Subcommands are `kebab-case`, their modules `snake_case`.
