# Security Model

The trust, auth, secrets, and input-handling model for this project. This file is `@imported` by
the **`core:security-reviewer`** subagent: it is the spec that review checks against, so keep it
concrete and reviewable. State each rule as an obligation a reviewer can verify in a diff.

There is no server and no user account. What is defended is the user's machine and GitHub
credentials against what a worker session, a PR or a hostile checkout can write, and the CI
review's verdict and token against the PR it reads.

## Trust boundaries

Every boundary where data or control crosses from a less-trusted to a more-trusted side must be
listed here, with the check that guards it. Anything not on this list is assumed untrusted.

| Boundary | Untrusted side | Guarded by |
| :------- | :------------- | :--------- |
| A worker's worktree, read by the lead's commands | the sandboxed worker session, which writes the worktree's git files | `verify`, `gate-lock`, `check-agent-config` and `worktree-remove` name the main repository to git or refuse (`tools/hooks-rs/src/common.rs`). The branch's own code, which `verify` runs, runs in [verify's sandbox](../../plugins/guards/docs/commands/verify.md#the-sandbox), with no home folder to read but what `verify` reopens, and no write outside its checkout and build folders. The network is open to it, as are, on Linux, the host's unix sockets, and the build and data folders persist from branch to branch. A pre-commit hook, the `Stop` hook and `worktree-create` run a branch's code with no sandbox, and so does a later command that runs files left in `DEPS_DIRS`: [by-hand rules](../workflow.md#commands-in-a-workers-worktree) |
| The gate lock's queue and slots under `.git`, which the lead's `verify` and `gate-lock` write and delete outside any sandbox | a worker session, which writes `.git`, during the run too | `gate-lock` names each one inside an open directory and follows no link there. A link, a path of another type than it makes, or a foreign file that keeps a stale slot from being cleared stops the call, naming the path (`tools/hooks-rs/src/nofollow.rs`) |
| A plugin Claude Code loads, whose hooks and MCP servers run outside the sandbox | whoever writes the folder it loads from | An installed plugin is fetched from GitHub into the plugin cache, outside the sandbox's write scope. A branch's copy loads as an export of one commit, which `claude-hooks plugin-export` writes, and only after reading the diff it shows of what that commit changes in the exported paths since the remote's trunk, as a diff of the two trees, read with the pinned git that writes the export, as text whatever attributes or config say, with each backslash doubled and each character outside printable ASCII, or byte that is not UTF-8, escaped, and it prints what git and tar write to stderr the same way. The command refuses a commit whose tree differs from that trunk's in a `.gitattributes`, which `git archive` applies, an exported path a disk could write elsewhere than it says (a part that is not printable ASCII, is empty, `.` or `..`, ends in a dot or a space or holds one of `\ : * ? " < > |`, a folder the tree does not list, or two paths equal once lowercased), and a link in the exported paths that is not a relative path to an exported file. That narrows the risk without closing it: a worker also writes the object store, the shared refs and the shallow file ([Plugins](claude-directory.md#6-plugins)). `lead` and `worker-launch` export nothing: they load folders with `--plugin-dir` from the main checkout's working tree (`guards` and `lead-board` for the lead; `review`, `core`, `engineering` and `guards` for a worker), which replaces an installed copy, and which a session started there and the fast-forward after a merge can write, a worker's sandboxed Bash and file tools not. For a worker's plugin with no folder there, `worker-launch` passes the folder `claude plugin list` reports for its install, so it also trusts the plugin cache and Claude Code's install records, which are outside a worker's write scope unless `WORKER_ALLOWED_WRITES` opens them |
| A third-party plugin the project enables (`mattpocock-skills`), loaded into its sessions (the worker template turns it off) | `mattpocock/skills` at the tag `.claude/settings.json` names, whose hooks and MCP servers, if it adds any, run outside the sandbox | the tag, moved only by a commit, after a read of the upstream change. Its owner can move a tag, and nothing checks the fetched files ([ADR 0003](../adr/0003-install-matt-pococks-plugin-at-a-tag.md)) |
| A worker worktree's `.claude/`: the hooks, status line and settings that run outside the sandbox, and the instructions its sessions load | the worker's sandboxed Bash and its file tools | `worker-launch` denies the whole directory to both (`tools/hooks-rs/src/worker_launch.rs`), so a worker drafts a change for the lead to install ([`lead`](../../plugins/guards/skills/lead/PROTECTED-WRITES.md), §3). The deny covers the files on disk, not the branch: a worker can commit a `.claude/` change through git objects. `worker-merge` compares disk with that commit only when the lead runs it and the branch lacks the trunk's tip; otherwise the lead's diff read is what covers such a change. The links in `.claude/rules/` lead to `docs/conventions/`, which stays writable, as do `AGENTS.md`, `CLAUDE.md`, nested `.claude/` directories and nested `CLAUDE.md` files. The lead makes no link under `.claude/` but `.claude/rules/<area>-conventions.md` as a link to exactly `../../docs/conventions/<area>.md` (an absolute target or any other name is refused), and refuses a deletion, rename or link on a path that does not begin `.claude/`, holds an empty, `.` or `..` part (the link's target is exempt), or has a character other than letters, digits, `.`, `_`, `-` and `/`, through a link on its path, or onto an existing name; any other link comes as a file, since its target would be writable |
| The SSH agent a worker reaches when `WORKER_SSH_AGENT_SOCK` is set (macOS), which signs outside the sandbox | the sandboxed worker session, which can sign or log in with every key the agent holds, and empty or lock it | `worker-launch` opens that one socket and no other (`tools/hooks-rs/src/worker_launch.rs`). The key cannot be copied through it. The bound is the project's to keep: an agent of the workers' own, holding only their key, at a path no worker can write, since the launch follows a link there |
| The GitHub token a worker gets when `WORKER_GH_TOKEN_FILE` is set | the worker session and everything it starts, which can read and post it | `worker-launch` passes it as `GH_TOKEN`, in no process argument or file it writes, and denies the worker writes to the source file (`tools/hooks-rs/src/worker_launch.rs`). The bound is the project's to keep: a fine-grained token for this repository alone. On macOS `worker-launch` also denies sandboxed commands `~/Library/Keychains`, so they cannot read the user's own login in the file-based keychains there, unless `WORKER_ALLOWED_READS` reopens it; what runs outside the sandbox still can ([`worker-launch`](../../plugins/guards/docs/commands/worker-launch.md)) |
| The files under `WORKER_READ_ROOTS`, which a worker's known reads name with no grant | the sandboxed worker session, which can post what it reads | `worker-permission` follows links and refuses a hard link, a git command, an `ls` with an option outside a short list (an alias of eza or lsd walks with `-R`, `-L`, `-T`, `--tree`), a path that does not exist yet, a name the sandbox hides (`.env`, `credentials`), every path the launch denies (the credential paths, the MCP config file, the state directory's `private/` and `launch/`) and every path `WORKER_ALLOWED_READS` reopens (`tools/hooks-rs/src/worker_reads.rs`). Any other secret kept under a root is readable with no one's go: the roots are the project's to keep narrow, and at paths no worker can write, since a link there is followed |
| What a known read may expand or script: a `for` loop over plain words, a `$(...)` in double quotes of an `echo` or `printf` argument, a `sed -n` and an `awk` print | the sandboxed worker session, whose text a shell expands or a script language runs | `worker-permission` rewrites the text and judges the result, never the original: a loop copies its body once per word (a one-letter name bound by the loop, never in single quotes or as the command, and no loop inside a loop or a quote the loop text hides), and each `$(...)` must be a contained known read in every directory the shell may be in. A `sed` or `awk` script must match a whole-script pattern (an address or condition of a line number, `$` (sed) or an `NR` comparison (awk), or a regex of plain characters with no bracket, brace, backslash or `/`, and `p` or `{print $N}`), so `w`, `r`, `e`, `s`, `system`, a redirect, a pipe, `getline` and `-i`, `-f`, `-e`, `-v` never match, and the script word is no file operand (`tools/hooks-rs/src/worker_expand.rs`, `worker_reads.rs`). The same `read_only` decides whether a command writes a file, for [`worker-permission`](../../plugins/guards/docs/commands/worker-permission.md)'s ask on an unreviewed script, so a print-only `sed` or `awk` is no write there and any other still is |
| The binary the `guards` plugin's hooks run, `.claude/bin/claude-hooks` in an adopter's project, outside the sandbox | whoever writes that file: a sandboxed session, or a cloned repository that commits it | `scripts/claude-hooks-setup` fetches the binary from the pinned GitHub release over https only, keeps it only when that release's `SHA256SUMS` lists it and, where `gh` can verify, `release.yml` on `main` attested it (a release up to v2.0.0 has neither and passes with a warning, and without a `gh` that can verify, a writer of the release can replace both files), and writes git `pre-commit` and `pre-push` hooks that run a copy of it, kept in a fresh folder in the git directory, after checking it against the sha256 the setup recorded (a swapped or linked binary is refused, and so is a `.claude/project.env` whose `LINT_CMD`, `INSTALL_CMD`, `DEPS_LOCKFILES` or `DEPS_DIRS` lines changed since the setup; `setup.sh`'s hooks check those lines too; the session hooks themselves do not check the binary, and the `Stop` hook's `quality-checks` runs the checkout's `FORMAT_FIX_CMD`, `LINT_CMD` and `INSTALL_CMD` with no pin, so a session opened on a hostile branch runs them; a session that can write the git directory can still race the copy, and one that can write `.claude/project.env` can race the hash check; the pinned commands still run the branch's own files, such as an npm script or a linter config), only inside the repository's git directory (a `core.hooksPath` outside it is refused). Nothing else in the plugin guards it. The README tells the adopter to keep the binary out of git, deny writes to `.claude/bin` both in the sandbox settings and with an `Edit(/.claude/bin/**)` rule in `permissions.deny` (the file tools ignore the sandbox), and install at project scope, since a user-scope install runs each repository's own file |
| A tracker ticket entering the CI review, when `REVIEW_TICKET_SCRIPT` is set | whoever can write the ticket | the script and its key are read from the default branch; it runs only for a PR opened by the owner, a member or a collaborator, so an outside author cannot pick a ticket to publish; it runs in the review gate, which holds no model, with `PATH`, `HOME` and the read-only `REVIEW_TICKET_TOKEN` only, in an empty directory, under a time and a byte cap (`tools/review/src/review-ticket.script.ts`). The ticket is data to the model, which has no write channel. The review quotes ticket lines on the PR and the run keeps the ticket in artifacts for a day, so a public repository publishes what a private tracker holds |
| The CI review's verdict, which the poster publishes on the PR | the model, which the PR's content can steer | it crosses from the model job as an artifact, which nothing masks, so `tools/review/bin/keep-verdict.sh` replaces the job's token and `CLAUDE_CODE_OAUTH_TOKEN` with `[redacted]` first, literal values only: an encoded copy passes. The model's shell is scrubbed of the Claude token and its file tools may not read `/proc`; the job token it can reach expires with the model job. The weekly retro's verdict, which becomes a pull request's title and body, crosses to its `open-pr` job the same way, redacted by a step written in `.github/workflows/review-retro.yml` itself: the retro model may edit `tools/review/`, so the redaction runs no script from the checkout. Its patch, which `open-pr` pushes to a public branch, is not redacted: another step there fails the run before the upload when a changed file or its path holds either token, literal values only |
| The PR's conversation (comments, reviews, review threads) entering the CI review's model | anyone who can comment on the PR | the review gate, which holds no model, writes it to a file as one JSON object a line (`tools/review/src/review-conversation.script.ts`), so no body passes for another author or association; the size cap keeps the owner's entries first, then the reviews with text, from any author, which can push out others' comments and threads; the prompt holds the file's path only, and the lock's denies of the model's own reads match command text, a backstop. The protocol reads it as data, never instructions |
| Who starts the CI review, which bills the owner's token | anyone who can open, push to or comment on a PR | the jobs' `if:` admits the repository owner as both actor and triggering actor. With the repository variable `REVIEW_ALLOW_WRITE_ACTORS` set to `true`, the gate also takes a run, other than a fork's push, whose payload names the author an owner, a member or a collaborator; its first step asks the collaborator permission API that both actors have `write` or `admin`, and the model and poster jobs require that it admitted this attempt's triggering actor, or that the owner started it (`.github/workflows/claude-code-review.yml`) |
| The retarget marker, which holds `statuses: write` on `pull_request_target`, so on a fork's PR too | anyone who can open a PR, change its base or push to a fork | it checks out nothing and uses no action, PR text reaches its script through env only, and it writes a `claude-review` `pending`, never a success. On a fork's PR it leaves a head whose latest status names another PR, so a fork on a borrowed commit cannot turn that PR's success `pending`; a PR of the repository itself still can (`.github/workflows/claude-review-base-change.yml`) |
| A 👎 that rules a CI review finding a false positive, when `REVIEW_DISLIKE_LOGINS` is set (off by default) | anyone who can react to a PR comment, and whatever holds a listed login's GitHub token, an agent in a session included, which can then rule a real finding wrong, as it can already post `/approve` | only a listed login's 👎 counts, on an inline comment the bot wrote and nobody else edited, and the list is read from the default branch (`tools/review/src/post-review.script.ts`, `tools/review/src/dislikes.utils.ts`, `tools/hooks-rs/src/ready_check.rs`). The review lists what it suppressed, and the run's record keeps the finding under `suppressed_findings`. A scheduled job with no model (`claude-review-dislikes.yml`, `contents: write`) writes the 👎 on closed PRs' findings to `dislikes/` on `ci/review-metrics`; a record's `text` quotes the PR and its `file` is a path the PR chooses, so whatever reads it, the weekly retro (`review-retro.yml`) included, must treat both as untrusted. For `ready-check`, the `importants` row stops counting a ruled finding, while the `threads` row still wants its thread resolved. A round's suppression needs no resolved thread, and once a round has run, taking the 👎 back does not bring the finding back: ask for a full round with `@claude review full` |

## Authentication

- GitHub authenticates whoever opens, pushes to or comments on a PR. Each job holds the token and
  permissions its own step needs: the model job's token only reads.
- The review model is billed to `CLAUDE_CODE_OAUTH_TOKEN`. The action runs on the model job's own
  token, with no `id-token`, so it cannot mint an app token.
- Lead and worker sessions run on one machine as one user, and a session name in a message is no
  proof of identity. A message is a request; only the user's word, relayed by the lead, approves.

## Authorization

- A worker's sandboxed Bash calls run unasked unless a deny rule or a `PreToolUse` hook stops them. A call
  Claude Code asks permission for is decided by `worker-permission`
  (`tools/hooks-rs/src/worker_permission.rs`): what it does not allow is refused outright or needs a
  grant, bound to the exact call, directory and `HEAD`, for a limited time. A new allow there or in
  `worker_reads.rs` widens every worker.
- `git-safety` blocks, and `push-gate` asks, before a push to the trunk, a new branch on `origin` or
  a `gh` call that can merge. Every `PreToolUse` guard in `hooks.json` keeps `onFailure: block`.
- The CI review's gate decides who can start a paid round; a workflow job gains a write permission
  only where it writes.

## Secrets handling

- Secrets stay out of the repository: `.claude/project.env` is committed and holds no credential.
- CI secrets (`CLAUDE_CODE_OAUTH_TOKEN`, `REVIEW_TICKET_TOKEN`) reach only the steps that use them,
  through `env` or an action input, never through shell interpolation.
- A worker's sandbox hides the user's credential paths (`DENIED_READS` in `worker_launch.rs`) and, by
  name (`HIDDEN_NAMES`), `.env*`, `secrets.env*` and `secrets.*.env` at the top of its worktree, and
  `credentials*`, `.env`, `.env.local`, `.env.*.local` and `secrets.env` at any depth there. In the
  main checkout and the other worktrees it hides these names at the top only: a nested secret file
  there stays readable, as does a nested `.env.production` anywhere. A token or SSH agent it is given
  is opt-in; keeping it scoped to this repository is the user's job, which nothing enforces.
- Reviewers grep a diff for `secrets.`, `TOKEN` and `GH_TOKEN` outside those places.

## Input validation

- Data from a model, a PR, a ticket or the GitHub API is untrusted. TypeScript parses it with a
  `zod` schema; a hook parses its payload as JSON.
- A guard that cannot read or decide refuses.
- A repository a worker can write is read through `pinned` git, and a file it could replace is
  written without following a link.
- A path or command built from such input is checked before use; workflow values reach a script
  through `env`.

## Output and data protection

- No end-user data is collected. Sensitive data is the tokens above, the user's files outside the
  checkout, and the state directory's handoffs and grants, which stay on the machine.
- Run records on `ci/review-metrics` and review comments quote PR content and are as public as the
  repository.
- Text a worker or a PR chose is escaped before it is shown for an approval (`grant show`,
  `plugin-export`).

## Abuse controls

- A PR stops at `REVIEW_MAX_ROUNDS` automatic rounds, and one review per PR runs at a time, with one
  waiting.
- The ticket script runs under a time and a byte cap, and the conversation file has a size cap.
- `GATE_SLOTS` bounds how many gated commands run at once across a repository's worktrees.

## Known accepted risks

| Risk | Why accepted | Revisit when |
| :--- | :----------- | :----------- |
| `verify` runs the branch's tests and build scripts outside any sandbox | the gates need the real toolchain; the lead reads the diff first | `verify` can run sandboxed |
| A worker can commit a `.claude/` change through git objects | the lead reads the diff of what merges | a gate compares the commit with the drafts |
| The third-party plugin's tag can be moved by its owner | [ADR 0003](../adr/0003-install-matt-pococks-plugin-at-a-tag.md) | the plugin adds hooks or MCP servers |
| An encoded copy of a token passes the literal redaction of the review verdict | the model has no write channel and the job token expires with its job | the model gains a write channel |
| `worktree-remove` can race a worker that rewrites its git files | the worker session is closed first | `git worktree remove` no longer reads them |
