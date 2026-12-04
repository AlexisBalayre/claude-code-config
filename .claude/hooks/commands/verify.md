# `verify`

Event: run before a push

Gates the committed tree of the current checkout: `check-agent-config` and `LINT_CMD` on what the branch changed, then, under `gate-lock`, the crate's cargo gates when the branch touches them, `TYPECHECK_CMD` and `TEST_CMD`.
A green run stamps the tree in the checkout's `verify-stamp`.
A dirty tree, or a HEAD or tree that changed during the run, stamps nothing.
With `GATE_SLOTS` above 1, verifies of different worktrees run their locked gates side by side, each in its own checkout.
The crate's cargo gates are skipped when the stamps file holds a green tree of an ancestor of the head, and `git diff --name-only` from that commit to the head lists only `.md` files that no crate gate reads: none under `tools/hooks-rs/` or `.claude/worker/`, none named by the gates' path list.
A stamp counts only when its tree is the tree of its commit.
`check-agent-config`, `LINT_CMD`, `TYPECHECK_CMD` and `TEST_CMD` still run, and the run prints `crate gates skipped: only docs changed since green tree <tree>.`, a line that does not start with `verify: `, so a red run's verdict is never that line.
Any other path in that diff, no stamped ancestor, or a stamps file that cannot be read runs the cargo gates.

# `verify <commit id>`

Event: run by the lead

Gates a commit a worker named, from the main checkout, in a checkout of the lead's store in the state directory: neither the base nor any file comes from the shared repository on trust.
It takes the full 40-character id, the base as `store` does, and the commands of the main checkout's `project.env`, so a branch's change to them is not applied.
It runs under a gate lock of the store's own, with the main checkout's `GATE_SLOTS`: once that many runs hold it, the next waits.
Each slot has its own checkout and cargo build directory: `verify/tree` and `verify/target` for the first, `verify/slot-<n>/tree` and `verify/slot-<n>/target` for slot `<n>`.
Both are kept from run to run: the next run moves the checkout to its head with `git checkout --force`, as `store` runs git (no hook, no fsmonitor, the store's objects only), and deletes every file the tree does not track, ignored ones too, so only the files that differ get a new mtime and cargo rebuilds only those.
A checkout whose `.git` is not an entry this store made is made again from scratch.
There it runs `INSTALL_CMD`, then the gates of `verify`; a green tree is stamped in `stamps` in the state directory, which `pre-push` accepts as it does a worktree's `verify-stamp`.
To clear the folders, delete `verify` in the state directory with no verify running; the next run builds from scratch.
A worker's sandbox cannot write them.
The whole output goes to `logs/verify-<first 7 of the id>.log` in the state directory, which the next run of that head replaces, and the command prints the verdict and the log's path: `verify: tree <tree> of <head> is green.` and `log: <path>` on exit 0, or the last `verify: ` line (`verify: red: <gates>`) and `log: <path>` on stderr, with the status of the run.
The log opens without following a link and is refused when it has another hard link, and `logs` is refused when it is a link: a refusal exits 2 with `cannot write the log`, before any gate runs.
The branch's code (install scripts, build script, tests) runs with the lead's rights, outside any sandbox.
It refuses as `store` does.
