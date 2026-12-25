---
paths:
  - "**/*.{ts,tsx,js,jsx,mjs,cjs,py,go,rs,java,kt,rb,php,cs,swift}"
---

# Core Conventions

Rules for every source file. Obligations only; system description belongs elsewhere.

## Altitude / YAGNI

Build the smallest thing that meets the requirement.

- **Inline by default.** No new file, helper, wrapper, param, option or interface with a single caller, unless a second caller exists today or a convention prescribes it.
- **No unreachable defensiveness.** No guard, `catch` or fallback for a state the types or the surrounding code already rule out. Error handling at seams (I/O, external calls, user input) is exempt.
- **Delete when replacing.** No shims, "removed" markers or backwards-compatibility re-exports.

## Comments

Default to none. A comment explains **why** (an invariant, unit, ordering or gotcha), never what the code says.

## Logging

Never log secrets or personal data. Identify actors by opaque ids.

## Structure

No hardcoded ports, URLs, timeouts or limits: they come from configuration.
