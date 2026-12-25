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

Obligations only.

<!-- TODO(adapt): replace each placeholder with this project's rules (read the test config and 3-5 existing tests first) or delete the section. -->

## Principles

- Test behaviour through public interfaces: a refactor that keeps behaviour must not break a test. Never test implementation details.
- Mock only at system boundaries (network, clock, filesystem, third-party services). Never mock the module under test or its internal collaborators.
- One reason to fail per test; name it by the behaviour it pins down.
- A bug fix lands with a test that fails without the fix.

## Framework and commands

<!-- TODO(adapt): test framework, how to run unit / integration suites (TEST_CMD in .claude/project.env runs in .claude/bin/claude-hooks verify), timeouts, coverage targets. -->

## Layout

<!-- TODO(adapt): where tests live (beside source or in a test/ tree), file naming, how a source file maps to its test, where shared fixtures and mocks live. -->

## Setup and mocks

<!-- TODO(adapt): mock/fixture conventions, per-test reset rules, fake timers, test data builders. -->

## Integration tests

<!-- TODO(adapt): what counts as integration here, which real dependencies they use, how external services are stubbed. -->

## Focus

<!-- TODO(adapt): what must always be tested per layer (e.g. authorization, error mapping, persistence queries). -->
