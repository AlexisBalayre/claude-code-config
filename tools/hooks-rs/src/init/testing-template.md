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

- Test behaviour through public interfaces: a refactor that keeps behaviour must not break a test.
- Mock only at system boundaries (network, clock, filesystem, third-party services).
- One reason to fail per test; name it by the behaviour it pins down.
- A bug fix lands with a test that fails without the fix.
