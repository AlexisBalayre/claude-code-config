# Test the hooks crate

Run from `tools/hooks-rs`.

## Run the tests

```bash
cargo nextest run   # when cargo-nextest is installed
cargo test          # otherwise; same results, slower
```

CI keeps `cargo test`.

## Mutation-test a file

A local tool, not a CI gate. Run it on the file you changed.

1. Generated mutants (operators, return values):

   ```bash
   cargo mutants --in-place -f src/<file>.rs -o <dir> -- --test <integration-test>
   ```

   `.cargo/mutants.toml` selects nextest. By default cargo-mutants copies only the crate
   directory, which breaks any test that reads a file outside it (`src/push_gate.rs` reads
   `CARGO_MANIFEST_DIR/../../.claude/settings.json`), so the run mutates the real tree in place and restores it. Do not
   edit sources while it runs, and check `git diff` after a run you interrupted: it can leave a
   mutant behind. `-o <dir>` keeps its output out of the tree.

   `--in-place` refuses `-j`. For parallel jobs, copy the repository out of the tree
   (`rsync -a --exclude target --exclude .git`) and make its root the workspace, so each job
   copies the whole repository and the paths outside the crate still resolve. The config there is
   the root's, hence `--test-tool`:

   ```bash
   printf '[workspace]\nmembers = ["tools/hooks-rs"]\n' > Cargo.toml
   cp tools/hooks-rs/Cargo.lock .
   cargo mutants -j 4 --test-tool nextest -f tools/hooks-rs/src/<file>.rs -o <dir> -- --test <integration-test>
   ```

2. Then a short hand-written list of domain mutants the tool cannot generate (a branch prefix
   hardcoded, a quoting rule dropped). Apply each by hand, run the tests, revert.

## Read a surviving mutant

A mutant that survives means no test fails when that behaviour changes. Either write a test that
fails on it, or name why it changes no behaviour (dead code, an equivalent rewrite) and move on.
