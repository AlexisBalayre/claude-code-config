# Test the hooks crate

Run from `tools/hooks-rs`.

## Run the tests

```bash
cargo nextest run   # when cargo-nextest is installed
cargo test          # otherwise; same results, slower (about 43% on tests/worker_launch.rs)
```

CI keeps `cargo test`.

## Mutation-test a file

A local tool, not a CI gate. Run it on the file you changed.

1. Generated mutants (operators, return values):

   ```bash
   cargo mutants --in-place -j 4 -f src/<file>.rs -- --test <integration-test>
   ```

   `.cargo/mutants.toml` selects nextest. `--in-place` is required: by default cargo-mutants
   copies only the crate directory, which breaks any `include_str!` that reads outside it
   (such as `../../../.claude/...`). In place it mutates the real tree and restores it.
   Do not edit sources while it runs. Add `--output <dir>` to keep `mutants.out/` out of the tree.

2. Then a short hand-written list of domain mutants the tool cannot generate (a branch prefix
   hardcoded, a quoting rule dropped). Apply each by hand, run the tests, revert.

## Read a surviving mutant

A mutant that survives means no test fails when that behaviour changes. Either write a test that
fails on it, or name why it changes no behaviour (dead code, an equivalent rewrite) and move on.
