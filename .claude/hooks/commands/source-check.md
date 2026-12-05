# `source-check`

Fires on: `SessionStart`

Warns when the binary was built from other sources than the checkout's `tools/hooks-rs` (its build embeds a hash of the crate's manifests, build script and `src/**/*.rs`, and of the three `.claude/worker/` templates it carries), so its guards may lag the checkout: run `bash setup.sh`, which fetches the matching release or builds it with cargo.
Silent when the crate is absent.
