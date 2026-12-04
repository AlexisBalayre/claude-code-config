# `worker-secrets`

Event: `PreToolUse`, matcher `Bash`

Registered only in the settings `worker-launch` writes for a worker, never in the shared `.claude/settings.json`.

Denies a Bash call that runs a secrets tool: the same check `worker-permission` applies (`op`, `vault`, macOS's `security`, `aws ssm` or `secretsmanager`, `gcloud secrets`, a script named for secrets), in any letter case (macOS's filesystem finds `SECURITY` as `security`) and behind the wrappers it unwraps (`env`, `sudo`, `exec`, `npx`, `bunx`, `pnpm|npm|yarn exec|dlx`).
A call that only names a tool in an argument, a string or a heredoc gets no decision.
Any other tool gets no decision.
A sandboxed call that `autoAllowBashIfSandboxed` runs never reaches `worker-permission`, and the Bash deny rules from the same table match the call's raw text, which misses another letter case and a package runner; this hook sees every Bash call, so it closes both.
A call the hook cannot split into plain commands (a redirect to a file, `<`, a subshell, a heredoc, an open quote), or one that holds a `#` or a `$(` anywhere (the splitter knows no comment, and a `$(` in double quotes looks like text), is judged by its words as well (a call it can split is still checked as plain commands, so a script file named for secrets stays seen, and either check can deny): quotes and backslashes are dropped as the shell drops them, a backslash-newline whole, and it is denied when its words, lowercased, hold a tool of the list (for `aws` and `gcloud`, with the subcommand word too) or a `npm`, `pnpm` or `yarn` with a `secrets*` script word, wherever they stand, so it can refuse a call that only names one, in a comment too.
Before that scan the state directory's path and the project root's are removed from the text, so a component of either named `vault`, `op` or `security` does not refuse the status append or a recorded merge command.
A backslash-newline is a continuation, not a command separator, except inside a comment, where the shell ends the comment at the newline.
It stays a text match, so some forms are not seen, such as a tool behind a `$x` expansion, a `function f {...}` body, `find -exec`, a backtick, `sh -c` or `eval`, a script file named for secrets behind a call the splitter cannot read, a comment line that ends in a backslash before a secrets line, a package script behind an option, a tool behind an option that takes a value (`pnpm exec --filter app`, `env -P dir`, `xargs -J %`), and a call the splitter misreads through `$'...'` quoting, a carriage return or bash 5.3's `${ ...; }`; the list is examples, not all of them.
