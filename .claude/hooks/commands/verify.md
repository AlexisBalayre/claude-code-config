# `verify`

Event: run before a push

Gates the committed tree of the current checkout: `check-agent-config` and `LINT_CMD` on what the branch changed, then, under `gate-lock`, the crate's cargo gates when the branch touches them, `TYPECHECK_CMD` and `TEST_CMD`. A green run stamps the tree in the checkout's `verify-stamp`. A dirty tree, or a HEAD or tree that changed during the run, stamps nothing. With `GATE_SLOTS` above 1, verifies of different worktrees run their locked gates side by side, each in its own checkout.

# `verify <commit id>`

Event: run by the lead

Gates a commit a worker named, from the main checkout, in a checkout of the lead's store in the state directory: neither the base nor any file comes from the shared repository on trust. It takes the full 40-character id, the base as `store` does, and the commands of the main checkout's `project.env`, so a branch's change to them is not applied. It runs under a gate lock of the store's own, with the main checkout's `GATE_SLOTS`: once that many runs hold it, the next waits. Each slot has its own checkout and cargo build directory: `verify/tree` and `verify/target` for the first, `verify/slot-<n>/tree` and `verify/slot-<n>/target` for slot `<n>`. Both are kept from run to run: the next run moves the checkout to its head with `git checkout --force`, as `store` runs git (no hook, no fsmonitor, the store's objects only), and deletes every file the tree does not track, ignored ones too, so only the files that differ get a new mtime and cargo rebuilds only those. A checkout whose `.git` is not an entry this store made is made again from scratch. There it runs `INSTALL_CMD`, then the gates of `verify`; a green tree is stamped in `stamps` in the state directory, which `pre-push` accepts as it does a worktree's `verify-stamp`. To clear the folders, delete `verify` in the state directory with no verify running; the next run builds from scratch. A worker's sandbox cannot write them. The branch's code (install scripts, build script, tests) runs with the lead's rights, outside any sandbox. It refuses as `store` does.
