`claude-hooks board [--notify <sent-file> | --inbox | --changes [--append]]` is the lead's command, not a hook: one screen of what every open PR and worktree waits on.
It reads the trunk's tip with `ls-remote`, fetching it if missing, then prints one row per open PR (head, branch, CI, review round and important count, the ready-check verdict, whether the head merges cleanly into origin's trunk, and the owner from the newest `STATUS` line of the handoffs in `$AGENT_WORK/handoffs`), and one `wt:` row per worktree with no PR.
A row gains `REVIEW UNSEEN` when CI posted a review after its owner's last `STATUS` line on that PR.
With `--notify`, it then prints a `<worker><TAB><message>` line for each such worker, once per reviewed commit: the keys already sent are kept in `<sent-file>`.
It exits 2 when it cannot build the screen: a usage error, a run outside the repository, a failed fetch, a PR list it cannot read, or no state directory.
With a `.claude/project.env` it cannot read, `--changes` and `--notify` exit 2 too; the screen says so, takes `GIT_TRUNK` from the environment (else `main`) and leaves `board-prs.json` as it was.

After the `wt:` rows, the board prints one `overlap: <path> | <names>` line for each file that two or more open PRs (`#<n>`) or worktrees (`wt:<dir>`) change.
A worktree on an open PR's branch counts as that PR, with its unpushed commits and uncommitted files.
A committed change counts only while the file still differs from the trunk's tip, so a branch left behind by its squash merge drops out until the trunk changes that file again.
A rename counts under both paths.
An `overlap: unknown for <name>` line says some of that PR's or worktree's files could not be listed, so a missing line there proves nothing.

Last, the board prints a `user: <text>` row for each line starting with `- ` in `user-actions.md` in the state directory, the lead's list of what only the user can do; a worker cannot write it, and with no file there is no row.

`claude-hooks board --inbox` prints no screen and calls neither origin nor GitHub.
It prints the lines of `lead-inbox.txt` in the state directory (the requests `worker-permission` announces) that no earlier `--inbox` run printed, with control characters dropped.
A `GRANT?` line is left out once its request is closed, with no file `requests/<id>.json` (granted or withdrawn) or one older than the 30-minute window, and a request id repeated among the lines of one run is printed once.
The file `lead-inbox.read` beside it holds the byte offset already printed, moved only after the lines are out, so a run that dies in between shows them again.
A line with no newline yet waits for the next run.
When that offset no longer ends a line (the inbox was cut or replaced), the whole inbox is printed.
In a lead with the `lead-board` mod (see [`lead`](lead.md)), the mod is the one that runs it: a second reader would take lines the mod then never delivers.
Before it reads, it checks the watch, when a worker worktree exists (an entry under `.worktrees/` of the main checkout): while `logs/watch.beat` is missing or too old (see [`watch`](watch.md)) it appends one `WATCH down: run claude-hooks workers to restart its window` line to the inbox, and sets the marker `logs/watch-down` in the state directory (`logs/` is the lead's alone, denied to a worker, so none can plant one) so the same outage adds no second one; a fresh beat clears the marker. The line then comes out of the read like any other, so a lead on the Monitor loop and one on the mod both get it.

`claude-hooks board --changes` reads the open PRs as the screen does but prints no screen, only a line for each action on a PR that is new since its last run, and nothing when none is: `#<n> ready <head>`; `#<n> needs <head>: <checks>`, once the head's `claude-review` status counts important findings (a verdict CI carried over to a trunk-merge or rebase head counts; a head whose status is pending or failed, one with no review round yet, and a draft print nothing), with `<checks>` the comma-joined names of the failing ready-check rows, such as `importants,threads`: its record is kept only while it fires, so it prints once for a head with the checks failing then, and again on a new head or when it clears and returns on the same one; `#<n> red <head> failed: <count>`, the number of failing CI runs, where `<head>` is the first 7 characters of the head, so a new head that is ready or red again prints again; `#<n> threads open, <total> in all`, which prints again when a thread is added, not when one resolves; and `#<n> conflict paths: <count>`, the number of files the head's merge into the trunk conflicts in.
The lines hold counts, a head and the fixed names of ready-check's rows, never a CI check name or a path, which a worker wrote: the lead reads the board for those.
`board-seen.txt` in the state directory holds the lines of the last run: an action that clears and comes back prints again.
The file, like `logs`, is the lead's alone: it is opened without following a link and refused with another hard link, and a failed write exits 2.
A PR whose state `gh` could not read has no action that run, so its actions print again at the next good read.

`claude-hooks board --changes --append` prints nothing: it appends those lines to `lead-inbox.txt` (as the shared inbox appender does) before it writes `board-seen.txt`, so a line the record has passed is always in the inbox; when the append fails the record does not move and the command exits 2.
`--changes --append` is what the watch calls once a cycle; no other caller should, or the watch would miss the actions it takes.

The screen (no flag) opens with `WATCH down: ...` after the trunk line when a PR is open or a worker worktree exists, and `logs/watch.beat` in the state directory is missing or too old, by the cycle length the beat itself records: see [`watch`](watch.md). `--notify`, `--changes` and `--inbox` print no such line on stdout.

Each run that prints the screen also leaves the open PRs' states in `logs/board-prs.json` in the state directory, with the time, for the workers' window tree (see [`worker-tmux`](worker-tmux.md)): for each issue, the number and one state word of the newest PR whose branch is `<WORKTREE_BRANCH_PREFIX>/issue-<N>` or `.../issue-<N>-<slug>`, `<N>` a number or a tracker id like `ENG-12`, a fork's PR left out.
A failed write warns and changes nothing else.
