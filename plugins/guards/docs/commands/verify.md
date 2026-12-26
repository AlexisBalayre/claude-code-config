# `verify`

Event: run before a push

Gates the committed tree of the current checkout: `check-agent-config` and `LINT_CMD` on what the branch changed, then, under `gate-lock`, the crate's cargo gates when the branch touches them, [the review tooling's gates](#the-review-toolings-gates) when it touches those, `TYPECHECK_CMD` and `TEST_CMD`.
The commands (`LINT_CMD`, `TYPECHECK_CMD`, `TEST_CMD`, `INSTALL_CMD`) come from the main checkout's `project.env`, never the worktree's own, and a command key left out stays empty: the environment is not consulted.
The git hooks `pre-commit` and `pre-push` that `setup.sh` writes run the main checkout's `.claude/bin/claude-hooks`, from a worktree too, while `verify`, run by hand, and the session hooks of the `guards` plugin run the checkout's own copy.
Where there is no main checkout (a separate git dir, a bare repository, one cloned into `<dir>/.git` included, a `core.worktree` elsewhere, a submodule), the commands and the git hooks' binary are the checkout's own.
A green run stamps the tree in the checkout's `verify-stamp`.
A dirty tree, or a HEAD or tree that changed during the run, stamps nothing.
The locked gates run without `AGENT_WORKER`, so no suite leaves a test out because a worker started the run.
With `GATE_SLOTS` above 1, verifies of different worktrees run their locked gates side by side, each in its own checkout.
The crate's cargo gates always run when the branch touches the crate or a file its tests read: this run never skips them for docs, because `verify-stamp` is a file the worktree's worker can write. Only the lead's run of `verify <commit id>`, below, may skip them.
A red run's last stderr line is `verify: red: <gate>`, followed by ` -- failing: <names>` when the gate's output names a failure: the failing cargo test binaries and, after a colon, up to three failing tests (`+N more` for the rest), else the first `error` or `Diff in` line of the output, else its first line, cut to 160 characters.

## The review tooling's gates

Where the tree holds `tools/review/package.json` and the branch changed `tools/review/` or one of the files listed below, `verify` and `verify <commit id>` also run, under the lock, `pnpm install --dir tools/review --frozen-lockfile`, `pnpm --dir tools/review typecheck` and `pnpm --dir tools/review test`, the commands of the `Review tooling` workflow.
The files listed are the review and retro workflows, `docs/how-to/use-the-ci-review.md`, the files of `plugins/review/skills/pr-ci-review/`, `plugins/review/agents/review-validator.md` and `plugins/review/agents/review-adjudicator.md`.
The tests also read `.claude/review-manifest.md`, which does not trigger the gates: an adopter fills it in, and the tests expect the shipped empty one.
No `project.env` key sets or skips them.
They need pnpm and the npm registry wherever they run.
They add no network access to a worker's sandbox, which reaches no registry unless `WORKER_ALLOWED_DOMAINS` names one: a worker commits and asks the lead to run `verify <commit id>`.
That run executes code the branch controls with the lead's rights: the package's scripts and tests, and the shell those tests take from the review and retro workflows.
Read the branch's whole diff first, not only `tools/review/`.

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

The crate's cargo gates are skipped when `stamps` holds a green tree of an ancestor of the head, and `git diff --name-only` from that commit to the head lists only `.md` files under `docs/` that no file of the crate names.
The top-level `README.md` and every other path (`plugins/`, `.claude/`, `setup.sh`, `tools/hooks-rs/`, an `.md` file anywhere else) can be read by a gate, so a change to one runs the cargo gates in full.
A docs page is named by the crate when any `.rs` file under `tools/hooks-rs/` `src`, `tests` (at any depth) or `build.rs` contains its path or its file name, so a test that opens `docs/how-to/x.md` is found by `x.md` even when the directory sits in another constant; the check reads the head's own files, so a new reader is found the run it arrives.
A crate file that cannot be read, or is a link, runs the cargo gates.
A stamp counts only when its tree is the tree of its commit and its commit is an ancestor of the head.
No stamped ancestor, a stamps file that cannot be read or a diff that cannot be listed runs the cargo gates.
`check-agent-config`, `LINT_CMD`, `TYPECHECK_CMD`, `TEST_CMD` and, where they apply, the review tooling's gates still run, and the log holds `crate gates skipped: only docs changed since green tree <tree>.`, naming the green tree it reused, a line that does not start with `verify: `, so a red run's verdict is never that line.
A skipped run stamps its own tree as any green run does, in the same format.

The whole output goes to `logs/verify-<first 7 of the id>.log` in the state directory, which the next run of that head replaces, and the command prints the verdict and the log's path: `verify: tree <tree> of <head> is green.` and `log: <path>` on exit 0, or the last `verify: ` line (`verify: red: <gates>`, with ` -- failing: <names>` as for `verify`) and `log: <path>` on stderr, with the status of the run.
The log opens without following a link and is refused when it has another hard link, and `logs` is refused when it is a link: a refusal exits 2 with `cannot write the log`, before any gate runs.
The branch's code (install scripts, build script, tests) runs with the lead's rights, outside any sandbox.
It refuses as `store` does.

Each locked gate step is announced by a `# step <nonce> <n>: <command>` line in the output, the nonce unique to the run, and the detail comes from the text after the red step's own marker, so a green step's output never names a red one and the markers of a nested verify in a step's output are ignored.
The detail has no control character and at most 160 characters.

# `verify <commit id> --test <binary>`

Event: run by the lead, as a fast lane

`verify --test <binary> <commit id>` is the same run.

Runs one cargo test binary on the commit, as `verify <commit id>` does up to `INSTALL_CMD` (the same checkout, gate lock and refusals), then `cargo test --release --locked --test <binary>` in `tools/hooks-rs` and nothing else: no `check-agent-config`, no lint, no other gate.
`<binary>` is a name of letters, digits, `_` and `-`; any other is refused with exit 2 before a gate runs.
It never stamps a tree and never touches `stamps` or what `pre-push` reads: only the full `verify` does.
Its output goes to `logs/verify-<first 7 of the id>-test-<binary>.log`, so a full verify's log stays.
A green run prints `fast lane: --test <binary> passed on <first 7 of the id>; not a verify, nothing stamped` and `log: <path>` on stdout, a line that does not start with `verify: `, so nobody reads it as a verify's verdict.
A red run prints `verify: red: <the cargo command> -- failing: <names>` and `log: <path>` on stderr, with the status of the run.
