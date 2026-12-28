# `worker-secrets`

Event: `PreToolUse`, matchers `Bash` and `mcp__.*`

Registered only in the settings `worker-launch` writes for a worker, never in the shared `.claude/settings.json`.

A deny of a call made inside a subagent, whose payload holds `agent_id`, tells it to use an allowed form or to report the call back to the session that started it, never to ask the lead.

It also denies, before the secrets check, a Bash call that carries a review marker (the word `review-cut` or `review-overrule` followed by a colon, in any letter case, quotes and backslashes dropped), which only the repository owner's own PR comment may carry: a plain `gh pr comment` never reaches `worker-permission`.

Before both, it denies a comment that holds a home path, an email address or a token, as `claude-hooks audit` reads them, so that none is published; a home path counts only where no name comes right before it, so a repository's own `home` folder passes. The reason names the kind, never the text. It reads `gh issue comment`, `gh pr comment`, `gh pr review`, `gh issue|pr close|reopen` with a comment, a `gh api` call that is a graphql mutation naming a comment, a reply or a review, a graphql call with `--input` (its file is read whatever it is called), or a REST call with a field whose arguments name `comment`, `repl` or `review` (a `GET` included: such a read passes with its parameters in the URL, as `?per_page=100`, instead of a field), and in an MCP call the strings under `body`, `comment` and each of `WORKER_TRACKER_OWN_KEYS` but the first, which names the ticket. Such a `gh` command must be the whole call, with no pipe, redirect or expansion, and a comment it reads from a file must be named by its full path under the state directory's `handoffs/`. `gh` PR titles and bodies, issue bodies and commit messages are not read here. It reads the command's text only, so a comment built by a script, `curl` or a `gh` alias passes: it guards a habit and is no boundary.

Denies a Bash call that runs a secrets tool: the same check `worker-permission` applies (`op`, `vault`, macOS's `security`, `aws ssm` or `secretsmanager`, `gcloud secrets`, a script named for secrets), in any letter case (macOS's filesystem finds `SECURITY` as `security`) and behind the wrappers it unwraps (`env`, `sudo`, `exec`, `npx`, `bunx`, `pnpm|npm|yarn exec|dlx`).
After a wrapper or a package runner, a secrets tool named anywhere later counts, so an option that takes a value (`pnpm exec --filter app op`, `env -P dir op`, `xargs -J % op`) hides nothing; a package script named `secrets*` counts behind any option (`npm --prefix x run secrets`).
A call that only names a tool in an argument, a string or a heredoc gets no decision, unless it holds a construct listed below as unreadable.
An `mcp__` tool call is denied, with no grant route, before the Bash checks, by the check `worker-permission` runs on it: a review marker, `frozen-allow` or `size-waiver` in the tool name or in any key or string of the input, `merge` or `enqueue` in the tool name, or a merge mutation name in the input (see `worker-permission` for how the input is decoded). It looks for no secrets tool, since an MCP input has no shell. Any other tool, and any other `mcp__` call that passes the comment check, gets no decision.
After the comment check, a sandboxed Bash call that is, byte for byte, the command `worker-merge` last printed for that worker (the `merge-command.<handle>-<N>` file in the state directory, as `worker-permission` reads it) gets no decision, since the hidden-name patterns in that command read as a secrets tool and `worker-permission` allows it; a changed byte, another worker's command, or a call that asks to leave the sandbox meets the check below.
A sandboxed call that `autoAllowBashIfSandboxed` runs never reaches `worker-permission`, and the Bash deny rules from the same table match the call's raw text, which misses another letter case and a package runner; this hook sees every Bash call, so it closes both.
A call the hook cannot read as plain commands is judged by its words as well (a call it can split is still checked as plain commands, so a script file named for secrets stays seen, and either check can deny). It cannot read: a redirect to a file, `<`, a subshell, a heredoc, an open quote, a `#` (the splitter knows no comment), and any of a `$` (an expansion, `$(`, `${ ...; }`, `$'...'`), a backtick, the word `function` or `eval`, `-exec` or `-execdir` (read as the shell reads them, so `ev''al` and `-ex''ec` count), a carriage return (bash keeps it in the word it touches, so the splitter does not read it as a separator), or a shell (`bash`, `sh`, `zsh`, `dash`, `ksh`, `fish`, `csh`, `tcsh`, `rbash`, `ash`, `mksh`, in any letter case) with `-c` after any options (code attached too, `-c'code'`). Any `fish` call with an option that may carry code (a short cluster holding `c` or `C`, as in `-ic'code'`, or any `--` long option, since fish takes any prefix of `--command`) is refused outright, not scanned: `fish script.fish` still runs. The word scan also refuses a `fish` word, decoded from `fi$'s'h` or `fi''sh`, followed by a `--` word or a short cluster holding `c` or `C`. A call that `shell_words` cannot read at all (an unbalanced quote or a trailing backslash) is refused whatever it holds, with a reason that tells the worker to rewrite it without them: bash joins `fi''sh` and `f\ish`, so no text match of such a call can be trusted. A command whose first word is an expansion (`$x foo`) is refused as unreadable; an expansion behind a wrapper or an assignment (`env $x foo`, `X=1 $x foo`) or a `$(...)` as the command word is not seen.
That scan drops quotes and backslashes as the shell drops them (and a `$` that opens a quote, `o$'p'`), reads a backslash-newline both whole and as a line break (a comment ends at the newline), and denies when its words, lowercased, hold a tool of the list (for `aws` and `gcloud`, with the subcommand word too), a `npm`, `pnpm` or `yarn` with a `secrets*` script word, or a script file named for secrets (a name that starts `secrets` with an extension, or one that holds `secret` and ends `.sh`, `.bash`, `.zsh`, `.py`, `.pl`, `.rb`, `.js`, `.mjs`, `.cjs`, `.ts` or `.mts`), wherever they stand, so it can refuse a call that only names one, in a comment too.
Before that scan the state directory's path and the project root's are removed from the text, so a component of either named `vault`, `op` or `security` does not refuse the status append or a recorded merge command.
A backslash-newline is a continuation, not a command separator, except inside a comment, where the shell ends the comment at the newline.
The cost is a false refusal of one command: a call with one of those constructs that also names `op`, `security` or another tool as a word, `sudo ls op`, `npm install secrets-lib`, a command that starts with an expansion (`$HOME/bin/x`), or a file named `secrets.md` inside such a call.

Left open, because no text shows them: a tool name built at run time (`eval "$x"`, `sh -c "$x"`, `p=p; o$p read`, a decoded `$'\x6f\x70'`), and a string run by another interpreter or reader (`echo "op read x" | sh`, `env -S "op read x"`, `find -ok`, `python3 -c`, `node -e`). Only a sandbox or a deny of the shell could close them. The list of forms is examples, not all of them.

## A script no reviewer saw

After every deny above, a Bash call that runs a shell script nobody reviewed gets `ask`, which `worker-permission` turns into a request for the lead's grant, or, for a subagent's call, denies with no request. It catches accidents. It is not a sandbox.

The call is split into commands at newlines, `;`, `&&`, `||`, `|` and `&`. A command runs a script when it is:

- `bash`, `sh`, `zsh`, `source` or `.`, then any `-e`, `-u`, `-x` and `-o <name>` flags (clustered too, as `-euo pipefail`), then a literal path (no `$`, `*`, `?`, `~` or backtick);
- a literal path that holds a `/` and ends `.sh`.

It asks when any of these holds:

- the file is missing, outside the worktree, or not byte for byte the main checkout's file at the same path. That is a working file, since a ref is one the worker could move. A worktree's own file is never the main checkout's copy, and with no main checkout named no file is reviewed;
- the path is relative and the call also holds a `cd`;
- another command of the call can write: it is neither a `cd` nor a known read, or it redirects a file other than `/dev/null` or a descriptor. Another script run counts as one. The script run's own redirect does not.

The check promises nothing for any other form, and a way past through one is by design: a wrapper or assignment before the command (`timeout`, `env`, `FOO=1`), `bash -c`, any other flag, `eval`, a script fed on stdin (`bash < x.sh`, a pipe, a heredoc), `$(...)`, a subshell, a group, a loop or an `if`, a variable or glob in the path, another shell, a path not ending `.sh` run directly, an alias, a function or `PATH`, a link, a second call that rewrites the file, whatever a reviewed script runs itself, and a call the splitter cannot read. A script a package manager runs is not this check's either. The other way, a heredoc body line that reads as a script run can ask though nothing runs.

## A GitHub issue write under another tracker

With a tracker recorded in the main checkout's `.claude/project.env` (`TRACKER_ID_PATTERN` or `WORKER_TRACKER_TOOL`, see [`worker-launch`](worker-launch.md)), the worker's ticket is not the GitHub issue of the same number, so after every deny a Bash call that holds either of these, with options anywhere before the verb or the path, gets `ask`, which `worker-permission` turns into a request for the lead's grant, or, for a subagent's call, denies with no request:

- `gh issue close`, `comment`, `delete`, `develop`, `edit`, `lock`, `pin`, `reopen`, `transfer`, `unlock` or `unpin`, on any number;
- `gh api` with `issues/<N>` in a word, `<N>` the worker's own issue number (the digits of a tracker id such as `ENG-12`), whatever the method, so a read asks too.

Without the ask, auto-allow would run a sandboxed call with no dialog. A `gh issue` call with none of those verbs among its words after `issue`, such as a plain `view`, `list`, `status` or `create`, gets no decision.
It catches accidents: a GraphQL mutation by node id and `issues/comments/<id>` name no issue number and go unchecked.
Code a wrapper is handed in quotes (`bash -c '...'`) is unread here, but `push-gate` asks on a quoted `gh`, which `worker-permission` then refuses with no grant route, tracker or not.
