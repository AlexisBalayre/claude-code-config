---
paths:
  - "**/test/**"
  - "**/tests/**"
  - "**/__tests__/**"
  - "**/*.test.*"
  - "**/*.spec.*"
  - "**/*_test.*"
  - "**/test_*.*"
---

# Testing

**Genre contract:** obligations only.

## Principles

- Test behaviour through public interfaces, not implementation details; a refactor that keeps behaviour must not break tests.
- Mock only at system boundaries (network, clock, filesystem, third-party services), never the module under test or its internal collaborators.
- One reason to fail per test; name tests by the behaviour they pin down.
- A bug fix lands with a regression test that fails without the fix.

## Framework and commands

- Rust: `cargo test` or `cargo nextest run` over `tools/hooks-rs/tests/`: [how to run and mutation-test](../how-to/test-the-hooks-crate.md).
- TypeScript: `vitest` with globals in `tools/review/test/`; 30 s timeout, no coverage threshold.

## Layout

- Rust: one integration test file per subcommand or contract in `tests/`, driving the built binary; shared fixtures in `tests/common/mod.rs`. A `#[cfg(test)]` module only for what the binary cannot reach.
- TypeScript: `test/unit/` for `*.utils.ts`, `test/integration/` for what spawns git, `tsx` or a workflow; import through the `@src` and `@test` aliases.

## Setup and mocks

- Each test builds its own repository in a `TempDir`; nothing reads the real checkout's git state or the user's git config.
- Run programs through `isolated`, `hook` and `git` from `tests/common`, which clear the environment.
- Fake an external tool with a script on `PATH`, written with `executable`.

## Integration tests

- Most tests are integration tests: real git, real shells, the real binary. GitHub and the network are always faked.
- Test a workflow's script by extracting it from the YAML and running it.
- A test a worker's sandbox cannot run skips through `sandbox_refuses` and still runs in CI.

## Focus

- A guard: what it refuses, what it lets through, and that an input it cannot parse is refused.
- A path or name from a worker or a PR: a link, a `..`, a hostile quoting.
- A shell script or parser that runs on macOS and Linux: test the macOS case on a Mac, unless the crate's tests run it and the change is on the `Sandbox scope` job's list in `hooks-rs.yml`, for which `Sandbox (macOS)` then runs them on macOS.
