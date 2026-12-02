# `audit <branch> [--terms <file>] [--text <file>]...`

Event: run by the lead

From the main checkout, reads what a push and its PR publish and prints one verdict: `AUDIT ok <head>`, or one `AUDIT hit <kind> <place>` line for each hit, and exits 1 on a hit. A hit line names its kind and where it sits, never the text it matched, which may be a secret. It reads `<branch>` from the lead's store as `store` does (see [`store`](store.md)): the added lines of the diff from the base, the names of the added and renamed files, each commit message from the base to the head, and each `--text` file (the PR title and body, or a reply), which it reads without following a link.

The kinds are `path` (a home path, `/Users/<name>` or `/home/<name>`), `email`, `token` (a GitHub, OpenAI, Slack or AWS key, or a private key header), `dash` (an em or en dash) and `binary` (a binary file, whose content has no line to read). A name sits at `filename:<n>`, the nth file of the diff, so it is never printed. A line sits at `<file>:<line>` of the added side, a message at `commit <id>:<line>` and a `--text` file at `<file>:<line>`. Three exact shapes are no `email`: the `noreply@anthropic.com` address ending a `Co-Authored-By:` trailer, a `git@<host>:` remote and `<name>@<version>`, whose domain is digits and dots. No domain is exempt.

`--terms <file>` lists names, one a line (blank lines skipped), that the audit finds as whole words in any case, in the same places. A hit is `AUDIT hit term <name> <place>`, so it prints the name from the file and nothing else of it. The audit does not check ticket keys: the lead's own read, or a term, does.

It exits 2 on a usage error, in a worker session, from inside `.worktrees/`, on a branch that does not exist, when the store cannot read the range, and on a `--terms` or `--text` file it cannot read or that is a link.
