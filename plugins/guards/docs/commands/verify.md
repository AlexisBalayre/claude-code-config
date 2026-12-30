# `verify`

Event: run before a push

Gates the committed tree of the current checkout: `check-agent-config` and `LINT_CMD` on what the branch changed, then, under `gate-lock`, the crate's cargo gates when the branch touches them, [the review tooling's gates](#the-review-toolings-gates) when it touches those, `TYPECHECK_CMD` and `TEST_CMD`.
The commands (`LINT_CMD`, `TYPECHECK_CMD`, `TEST_CMD`, `INSTALL_CMD`) come from the main checkout's `project.env`, never the worktree's own, and a command key left out stays empty: the environment is not consulted.
A `project.env` that is empty, or missing where the main checkout's branch commits none, gives no commands; one that cannot be read or is not UTF-8 makes `verify` exit 1 and name it.
The git hooks `pre-commit` and `pre-push` that `setup.sh` writes run the main checkout's `.claude/bin/claude-hooks`, from a worktree too, while `verify`, run by hand, and the session hooks of the `guards` plugin run the checkout's own copy.
What `verify` does in each kind of repository, and whose commands it runs. "Own" means those of the checkout it is started in, which is where there is no main checkout; the git hooks' binary is then the checkout's own too.

| Started in | `verify` | Commands |
| --- | --- | --- |
| A main checkout, or a linked worktree of one, inside `.worktrees/` or outside, except as in the next two rows | taken | main checkout's |
| A main checkout, or a linked worktree of one, whose main folder lacks the `.claude/project.env` that its branch commits, a git directory kept apart and named `.git` included | refused: the commands cannot be found. Restore the file, or, where the folder only keeps the git directory, move that to one not named `.git`. In the main checkout itself an uncommitted deletion is refused first as a dirty tree: restore it, do not commit it. An uncommitted change there that leaves the file unreadable can be refused as a dirty tree too, without naming it | |
| A main folder without that file, where git cannot read what its branch committed (a branch with no commit included), or whose `.git` holds a `commondir` file or has `extensions.worktreeConfig` on | refused | |
| A git directory kept apart and named `.git` whose branch commits no profile: a checkout of it, or a linked worktree outside its `.worktrees/`. A worktree under `.worktrees/` is refused outside a worker, and the folder that holds the git directory is refused as a dirty tree | taken | those of the folder that holds it, so none where it has no profile |
| A checkout with a separate git directory not named `.git`, or a linked worktree of it outside its `.worktrees/` | taken | own |
| A linked worktree under `.worktrees/` of a checkout with a separate git directory not named `.git` | refused outside a worker, taken in a worker's own run | own |
| A linked worktree of a bare repository, one cloned into `<dir>/.git` included | taken | own |
| A bare repository's own folder, or the folder `<dir>` that holds a bare `<dir>/.git` | refused | |
| With `core.worktree` elsewhere: a linked worktree | taken | own |
| With `core.worktree` elsewhere: the folder that holds `.git` | taken outside a worker, refused in a worker's own run | own |
| The folder `core.worktree` names, which holds no `.git` | refused | |
| A submodule, or a separate clone kept inside a checkout | refused: run `verify` from the checkout. A submodule's git hooks still run, with its own binary | |
| A repository with no profile kept inside another one, a home folder under git say | refused | |
| A project with no profile that is no linked worktree, reached through a link in a home folder under git | refused: start it from the project's real path | |

A worktree kept inside a bare repository's folder is taken, but the sandbox locks that folder, so a gate cannot write in its checkout.

`verify` stops where git takes, for the folder it is started in, no repository, or one other than that of the checkout around it: the outermost folder that holds `.git` and either is a linked worktree or holds `.claude/project.env`, else the outermost that holds `.git`. A step can leave a repository below a checkout, a bare one included, and its config names programs git runs. It stops as well where that checkout's `.git` folder holds a `commondir` file or its repository has `extensions.worktreeConfig` on, as git would read config a worker writes. It also stops where the folder is reached through a link that leaves its checkout (what a linked `.worktrees` leads to counts where it shares the repository; a link held by a repository with no profile that is no linked worktree may lead into a checkout that is one or has one), which it reads from the shell's `PWD`: a caller whose `PWD` does not name the folder is not checked. Two cases are not covered. Below a checkout that holds no profile and is no linked worktree (a branch that deletes its profile leaves a main checkout so), or reached from it through a link, a planted repository that brings a profile, or is laid out as a linked worktree, counts as the checkout. Where `.git` is a file, a `commondir` in the folder it names is followed, though no step can write there.
A green run stamps the tree in the checkout's `verify-stamp`.
A dirty tree, or a HEAD or tree that changed during the run, stamps nothing.
The locked gates run without `AGENT_WORKER`, so no suite leaves a test out because a worker started the run.
With `GATE_SLOTS` above 1, verifies of different worktrees run their locked gates side by side, each in its own checkout.
The crate's cargo gates always run when the branch touches the crate or a file its tests read (the pages of `plugins/guards/docs` excepted): this run never skips them for docs, because `verify-stamp` is a file the worktree's worker can write. Only the lead's run of `verify <commit id>`, below, may skip them.
A red run's last stderr line is `verify: red: <gate>`, followed by ` -- failing: <names>` when the gate's output names a failure: the failing cargo test binaries and, after a colon, up to three failing tests (`+N more` for the rest), else the first `error` or `Diff in` line of the output, else its first line, cut to 160 characters.

## The sandbox

`verify` and `verify <commit id>` run the branch's code in a sandbox: `INSTALL_CMD`, `LINT_CMD` and the locked gates, under `/usr/bin/sandbox-exec` on macOS and `bwrap` on Linux. Git, the gate lock, the stamps and `check-agent-config` stay outside it.

- **Reads:** everything but home folders, temp folders, mounted volumes, the state directory and the main checkout. The checkout, its git directories, the run's build folders, on Linux with no [host list](#the-host-list) what `/etc/resolv.conf` links to, rustup's toolchains and the folders of `PATH` that lie in one of those (a `bin` with its `lib`, `libexec` and `include`) are reopened, as are the space-separated paths of `VERIFY_ALLOWED_READS`. A `PATH` entry in a folder the code writes or in another worktree reopens nothing, and `verify` says nothing of it. Nothing is reopened through a link kept below the main checkout, a worktree or a folder the code writes, whether that link is a `PATH` entry, its `lib`, `libexec` or `include`, or a path of `VERIFY_ALLOWED_READS`: where the target stays closed, `verify` names it, to be listed there instead. The other worktrees, wherever kept, are unreadable, their env files included. Where git names no main checkout, its primary tree is not among them: outside the closed folders it stays readable, and a link in it is followed. On macOS a closed file of the main checkout still answers `stat`, so a tool that searches parent folders finds it and then fails to open it: Cargo in a linked worktree inside the main checkout does so with the main checkout's `.cargo/config.toml`, which the sandbox refuses. Name such a file in `VERIFY_ALLOWED_READS`. The credential paths a [worker's launch](worker-launch.md) denies stay unreadable, except the `WORKER_MCP_CONFIG` file, which `verify` does not hide by that key: it is readable wherever nothing else here closes it. On macOS a hard link or a clone can be made of a writable file only, and the code cannot open a terminal it did not make or read about a process outside its sandbox. No process's arguments or environment can be read through `sysctl`, its own included. On Linux, a `verify` run as root still reads the files root may read in the places that stay open.
- **The main checkout's profile:** a command that reads it, such as `pre-commit`, does not get it when a gate of `verify` runs it in a linked worktree of a main checkout. On Linux it reads the closed checkout's `project.env` as missing, so `pre-commit` skips lint and passes. On macOS, where the main checkout's parent folder is closed too, as under a home folder, git cannot name the main checkout, so the command reads the worktree's own `project.env`, which the branch wrote. `verify`'s own commands still come from the main checkout.
- **Secrets of a live checkout:** `.worktrees/` is unreadable, and so is each file git does not track that is named as an env or credential file (`.env*`, `secrets.env*`, `secrets.*.env`, `credentials*`) or lies in a folder so named, those of a submodule or nested repository included. A submodule's tracked files of such a name are hidden too. What such a file that is a link leads to inside the checkout is hidden, a tracked file too; a target outside the checkout is not followed. Nothing is hidden under `node_modules/`, `target/`, `site-packages/` or a folder of `DEPS_DIRS`, a submodule there included. A folder of yours that cannot be read or searched stops `verify`; another user's is passed over, so a secret below one of mode 711, which the code can open by its path, is not hidden.
  A source or built file of such a name (`config/credentials.py`, `dist/credentials.js`) is hidden when git does not track it, so a gate that reads it turns red, and so does one that rebuilds or cleans it (`rm -rf dist && tsc`): delete it before the run, or name its folder in `DEPS_DIRS`, in the main checkout's `project.env` for a linked worktree, in the environment for the main checkout. With `DEPS_LOCKFILES` set, `ensure-deps` acts on that folder too.
- **Moves:** no folder above a hidden file or `.claude/`, inside a writable one, can be moved. On macOS it cannot be cloned either. On Linux such a folder is a mount of its own, so a rename or a hard link into or out of it fails as across filesystems and `rm -rf` cannot remove it. `verify` also stops when a step moved or replaced a hidden file, or repointed a link on the way to it: it looks before a step, before the stamp and at every exit it chooses, not when a signal such as SIGINT or SIGTERM stops the run. On macOS a step that calls `setsid` outlives `verify` and can repoint such a link after the last look. Restore it before the next run: on Linux a link to a secret takes no mask, and once it is gone the next run no longer knows to hide what it led to.
- **Writes:** the checkout, a `HOME` and a `TMPDIR` made for the run, `CARGO_TARGET_DIR`, a `CARGO_HOME` of its own and, in a live checkout, `verify-data` in the state directory, which is `XDG_DATA_HOME` there. Never the checkout's `.git`, a git directory or, in a live checkout, `.claude/`, and none of the writable folders can itself be moved or removed. `verify` stops on a link or a file where its cargo or build folder goes, or, in a live checkout, `.claude/`, which it makes when absent.
- **Environment:** a short list of variables only: `PATH` and the user, terminal, locale, CI and toolchain ones. Proxy and certificate variables are among those left out; with [a host list](#the-host-list), `verify` sets its own proxy ones. No token reaches the code, its input is closed and it has no controlling terminal. On macOS the selected developer tools' `git` comes before `/usr/bin` on `PATH`, whose shim writes a cache outside the sandbox.
- **Network:** closed to all but the hosts of `VERIFY_ALLOWED_DOMAINS`, where it lists one ([below](#the-host-list)). With none, open: on Linux that includes the host's unix sockets the reads above reach and its abstract sockets, so a service that listens there (a container engine, say) can act for the code outside the sandbox.
- **macOS:** no Apple Events, no Launch Services, no keychain, no unix socket outside the writable folders, and with a host list none outside the run's `HOME` and `TMPDIR`.

`CARGO_HOME` is `verify-cargo-home` beside `CARGO_TARGET_DIR` where that names a folder outside the checkout and the main checkout, as in `verify <commit id>`, and in the state directory otherwise. It is kept between runs, as the build folder is, so one branch's code can change what a later run builds; its `config`, `config.toml`, `env` and `bin` are deleted as each run starts, and `verify` stops where one cannot be.
`verify-data` keeps what an install leaves outside the checkout for the next run, such as uv's Pythons; every checkout of the repository and every branch share it, so a verify of one branch can rewrite a Python that the main checkout's venv links to, and what a tool keeps in `HOME` instead goes with the run. Where it cannot be made, the run uses a folder that goes too.
A tool that keeps a store under `XDG_DATA_HOME`, as pnpm does, may then find another store outside `verify` than inside it: pin it in the project (pnpm's `store-dir`). This repository's `tools/review` pins none, so delete `tools/review/node_modules` if pnpm reports an unexpected store.
Before any command of its own, `verify` drops from `PATH` each relative entry and each one in the main checkout, any worktree of the repository, the tree it verifies or `CARGO_TARGET_DIR`; the branch's commands get the whole `PATH`. It stops if none is left.
A run that a signal ends leaves its `HOME` and `TMPDIR` under `/tmp`; a run a day or more later deletes them.

Before any of the branch's code, `verify` checks the sandbox: it must refuse a read of a file outside, a read through a hard link and a write outside, and with [a host list](#the-host-list) a way past the proxy. Where it cannot sandbox, `verify` stops with `verify: red: cannot run the branch's code in a sandbox: <reason>`: an unsupported system, `bwrap` not installed, user namespaces that AppArmor restricts (Ubuntu 24.04: `sysctl kernel.apparmor_restrict_unprivileged_userns=0`), or a container that allows no user namespaces.
`VERIFY_SANDBOX="off"` in the environment runs the code with no sandbox; no `project.env` can.
`VERIFY_ALLOWED_READS` and, for what stays hidden, `DEPS_DIRS` come from the main checkout's `project.env`, or the environment for a key it leaves out. Where the tree verified is the main checkout itself, or git names none, the branch wrote that file: only the environment is read. `verify` says which key of the file it left aside.
A worker's own `verify` on macOS cannot start a sandbox inside the worker's: where `sandbox-exec` refuses for that reason, `~/.ssh` cannot be listed and the home folder cannot be written, it says so and runs under the worker's sandbox alone. Any other failure stops it.

The verdict line of a green run ends with what contained it: `Sandbox: seatbelt.`, `bwrap.`, `off.` or `worker sandbox, not verify's.`. The line before it counts the lines the gates print that start `SKIPPED `.

## The host list

`VERIFY_ALLOWED_DOMAINS` holds the hosts that the code reaches, separated by spaces: `name`, `*.suffix` (every name below `suffix`, not `suffix` itself), an IPv4 address or `[v6]`, each for port 443, or with `:port` for another.
It comes from where `VERIFY_ALLOWED_READS` does: the main checkout's `project.env`, or the environment where the file leaves the key out.
Where the tree verified is the main checkout itself, or git names none, the environment's list holds when it has one, else the file's: the branch wrote that file, and an empty list would be the looser choice.
`verify` says which of the two the list came from. A word that names no host stops it. An empty list, `""`, leaves the network open.

The code reaches a proxy that `verify` runs outside the sandbox, at the address in `HTTP_PROXY` and `HTTPS_PROXY`, and nothing else. That address holds a password made for the run, without which the proxy answers `407`. No argument list holds it; a program that can read the environment of another of your processes can still take it and use the proxy.

- The proxy answers `CONNECT` only, so a tool that sends plain `http://` requests to a registry, or takes no proxy from the environment, gets no network. It prints `proxy: refused <host>:<port>: <why>` for a `CONNECT` whose host or address it refuses, and nothing for a `405` or a `407`.
- A listed name that resolves to a loopback, private, link-local, multicast, carrier-grade NAT, benchmarking (`198.18.0.0/15`) or reserved (`240.0.0.0/4`) IPv4 address is refused, as is an IPv6 one outside global unicast (`2000::/3`) or in Teredo (`2001::/32`) or 6to4 (`2002::/16`). A listed address is taken as written, this machine's own included: the proxy runs on the host on both systems, so `127.0.0.1:8080` reaches the host's service there. `NO_PROXY` holds `localhost`, `127.0.0.1` and `::1`, so a client that reads it reaches such an entry only where it is told to use the proxy.
- No name resolves inside the sandbox.
- A listed host that takes uploads can receive what the code reads. The proxy sees the name the code asks for, not what goes through the tunnel, so a host that serves other sites by the same address can be asked for them.
- **macOS:** a server the code starts on `localhost` accepts connections, but the code cannot connect to it, so a test that does turns red. `trustd` is not reached either, so a tool that checks certificates through the system can fail.
- **Linux:** the code has a network of its own, with its own loopback and none of the host's abstract sockets. `/var` and `/srv` are closed, what `/etc/resolv.conf` links to is not reopened, and each unix socket that `/proc/net/unix` lists as a sandboxed command starts is covered. The locked gates are one such command and share that list: a socket the host binds during the first stays reachable by the later ones. The code also reaches a socket bound by a relative path, renamed since or bound from another network namespace. Each of these counts only where the socket lies in a folder the code can read, such as `/opt`, `/usr`, `/etc` or a path of `VERIFY_ALLOWED_READS`.

With `VERIFY_SANDBOX="off"`, and in a worker's own `verify` on macOS, no list is enforced, and `verify` says so.

## The review tooling's gates

Where the tree holds `tools/review/package.json` and the branch changed `tools/review/` or one of the files listed below, `verify` and `verify <commit id>` also run, under the lock, `cd tools/review && pnpm install --frozen-lockfile`, then `pnpm typecheck` and `pnpm test` the same way: the three steps of the `Review tooling` workflow.
The files listed are the review and retro workflows, `docs/how-to/use-the-ci-review.md`, the files of `plugins/review/skills/pr-ci-review/` and the files of `plugins/review/agents/`.
The tests also read `.claude/review-manifest.md`, which does not trigger the gates: an adopter fills it in, and the tests expect the shipped empty one.
No `project.env` key sets or skips them.
They need pnpm and the npm registry wherever they run. Each starts inside `tools/review` instead of using `--dir`: Corepack takes the pnpm version pinned in the folder it starts from, and the run's `HOME` holds no default.
With [a host list](#the-host-list) it must name the registry.
They add no network access to a worker's sandbox, which reaches no registry unless `WORKER_ALLOWED_DOMAINS` names one: a worker commits and asks the lead to run `verify <commit id>`.
That run executes code the branch controls: the package's scripts and tests, and the shell those tests take from the review and retro workflows.
[The sandbox](#the-sandbox) contains it, with the network open unless [a host list](#the-host-list) is set, so read the branch's whole diff first, not only `tools/review/`.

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
On Linux, a worktree of the main checkout removed while this run is going can turn a later step red: where `bwrap` cannot make its mount point again (a worktree kept outside every folder the sandbox closes), or where `VERIFY_ALLOWED_READS` names a path in it. Run it again.

The crate's cargo gates are skipped when `stamps` holds a green tree of an ancestor of the head, and `git diff --name-only` from that commit to the head lists only `.md` files under `docs/` that no file of the crate names.
The top-level `README.md` and every other path (`plugins/`, `.claude/`, `setup.sh`, `tools/hooks-rs/`, an `.md` file anywhere else) can be read by a gate, so a change to one runs the cargo gates in full.
A docs page is named by the crate when any `.rs` file under `tools/hooks-rs/` `src`, `tests` (at any depth) or `build.rs` contains its path or its file name, so a test that opens `docs/how-to/x.md` is found by `x.md` even when the directory sits in another constant; the check reads the head's own files, so a new reader is found the run it arrives.
A crate file that cannot be read, or is a link, runs the cargo gates.
A stamp counts only when its tree is the tree of its commit and its commit is an ancestor of the head.
No stamped ancestor, a stamps file that cannot be read or a diff that cannot be listed runs the cargo gates.
`check-agent-config`, `LINT_CMD`, `TYPECHECK_CMD`, `TEST_CMD` and, where they apply, the review tooling's gates still run, and the log holds `crate gates skipped: only docs changed since green tree <tree>.`, naming the green tree it reused, a line that does not start with `verify: `, so a red run's verdict is never that line.
A skipped run stamps its own tree as any green run does, in the same format.

The whole output goes to `logs/verify-<first 7 of the id>.log` in the state directory, which the next run of that head replaces, and the command prints the verdict and the log's path: `verify: tree <tree> of <head> is green. Sandbox: <what>.` and `log: <path>` on exit 0, or the last `verify: ` line (`verify: red: <gates>`, with ` -- failing: <names>` as for `verify`) and `log: <path>` on stderr, with the status of the run.
The log opens without following a link and is refused when it has another hard link, and `logs` is refused when it is a link: a refusal exits 2 with `cannot write the log`, before any gate runs.
The branch's code (install scripts, build script, tests) runs in [the sandbox](#the-sandbox).
It refuses as `store` does, and, as `verify` does, where the commands cannot be found or read.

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
