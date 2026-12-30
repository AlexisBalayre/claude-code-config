// flock, setsid and signals have no safe std form.
#![allow(unsafe_code)]
//! `watch [--once]`: the lead's watch, run in the `watch` window of the workers' tmux session.
//! Each cycle it runs `merge-poll` and `board --changes --append` as the lead would, and with
//! `GITHUB_APPROVERS` set `thread poll`, which also sets the `needs-answer` label. Those commands
//! append what they report to `lead-inbox.txt`, as `verify-queue run` appends its own results:
//! the watch appends nothing there.

use crate::common::{agent_work, ensure_dir, write_nofollow, Config};
use crate::{app_token, pinned, thread};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{exit, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a command of a cycle may take: a network call that lost its connection while the
/// machine slept can wait for good.
const LIMIT: Duration = Duration::from_secs(300);
/// What a command past `LIMIT` gets between SIGTERM, on which git removes its lock files, and
/// SIGKILL.
const GRACE: Duration = Duration::from_secs(2);

/// The process group of the command that is running, `SPAWNING` while one is starting, or 0.
static GROUP: AtomicI32 = AtomicI32::new(0);
const SPAWNING: i32 = -1;
/// A signal that came while `GROUP` was `SPAWNING`.
static PENDING: AtomicI32 = AtomicI32::new(0);

/// The seconds between cycles: `WATCH_SECS` of the main checkout's `project.env` (else of the
/// environment), 60 when unset or not a positive number. The watch, `board` and `workers` all
/// resolve it here, so they agree.
pub fn cycle_secs(main: &Path) -> u64 {
    Config::load(main)
        .get("WATCH_SECS")
        .parse()
        .ok()
        .filter(|secs| *secs > 0)
        .unwrap_or(60)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether the watch has gone quiet: no beat in `logs/watch.beat`, or one older than both three
/// cycles and a command's `LIMIT` plus one cycle.
/// The beat is `<time> <secs>`: the cycle length is the writer's own, so no environment splits
/// the writer from its readers; a beat without one falls back to `cycle_secs`.
pub fn down(main: &Path, work: &Path) -> bool {
    let text = std::fs::read_to_string(work.join("logs/watch.beat")).unwrap_or_default();
    let mut parts = text.split_whitespace();
    let Some(beat) = parts.next().and_then(|time| time.parse::<u64>().ok()) else {
        return true;
    };
    let secs = parts
        .next()
        .and_then(|secs| secs.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or_else(|| cycle_secs(main));
    now().saturating_sub(beat) > (3 * secs).max(LIMIT.as_secs() + secs)
}

/// Send the signal on to the running command's group, then die of it: the command has a session
/// of its own, so the terminal's signals and a killed window reach only the watch. While a command
/// is starting and has no group yet, only record it.
extern "C" fn forward(signal: libc::c_int) {
    let group = GROUP.load(Ordering::SeqCst);
    if group == SPAWNING {
        PENDING.store(signal, Ordering::SeqCst);
        return;
    }
    unsafe {
        if group > 0 {
            libc::kill(-group, signal);
        }
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

/// Name the command's group to `forward`, 0 when none started, and act on a signal recorded since.
fn started(group: i32) {
    GROUP.store(group, Ordering::SeqCst);
    let signal = PENDING.swap(0, Ordering::SeqCst);
    if signal != 0 {
        forward(signal);
    }
}

/// Run `command` in a session of its own: no terminal to prompt on, and one group that holds its
/// `git`, `ssh` and `gh`. None when it outlasted `limit` and the group was ended.
fn run_within(command: &mut Command, limit: Duration) -> std::io::Result<Option<ExitStatus>> {
    // No pipe: a process the command leaves behind could hold one open.
    command.stdin(Stdio::null()).stdout(Stdio::null());
    // Only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    // Marked first: the child is in a session of its own before `spawn` returns.
    GROUP.store(SPAWNING, Ordering::SeqCst);
    let mut child = command.spawn().inspect_err(|_| started(0))?;
    let group = child.id() as i32;
    started(group);
    let deadline = Instant::now() + limit;
    let ended = loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                // No wait until after SIGKILL: the unreaped leader keeps the group id its own.
                unsafe { libc::kill(-group, libc::SIGTERM) };
                std::thread::sleep(GRACE);
                unsafe { libc::kill(-group, libc::SIGKILL) };
                break child.wait().map(|_| None);
            }
            ended => break ended,
        }
    };
    GROUP.store(0, Ordering::SeqCst);
    ended
}

/// Write `<time> <secs>` to `logs/watch.beat`: to a new file, then renamed over the last beat,
/// since `down` reads a file emptied for writing as no beat. It lives in `logs/`, which a worker
/// is denied whole: on Linux a rename over a file denied by name removes that deny.
fn beat(main: &Path, work: &Path, log: &mut dyn Write) {
    let logs = work.join("logs");
    let beat = logs.join("watch.beat");
    // Named for the process: `--once` takes no lock, so two can write at once.
    let new = logs.join(format!("watch.beat.{}", std::process::id()));
    let line = format!("{} {}\n", now(), cycle_secs(main));
    let written = ensure_dir(&logs)
        .and_then(|()| write_nofollow(&new, line.as_bytes()))
        .and_then(|()| std::fs::rename(&new, &beat));
    if let Err(error) = written {
        let _ = std::fs::remove_file(&new);
        let _ = writeln!(log, "watch: {}: {error}", beat.display());
    }
}

/// One pass: `app-token` with a GitHub App set, then `merge-poll` and `board --changes --append`,
/// which append what they report to the inbox. A command past `limit` ends the pass. Returns
/// whether every command succeeded, and beats when they did. A `healthy` watch, one whose last
/// pass succeeded, also beats before each command until one fails: a slow command then does not
/// show as down, and a watch that fails every cycle still does.
fn cycle(
    exe: &Path,
    main: &Path,
    work: &Path,
    limit: Duration,
    healthy: bool,
    log: &mut dyn Write,
) -> bool {
    let mut ok = true;
    // `--append` has board write the lines to the inbox itself, before it moves its record: a
    // line the record has passed is then always in the inbox.
    let mut steps = vec![&["merge-poll"][..], &["board", "--changes", "--append"]];
    // First, so a slow command does not delay the workers' token.
    let config = Config::load(main);
    if app_token::app_id(&config).is_some() {
        steps.insert(0, &["app-token"]);
    }
    if thread::approvers(&config).is_empty() {
        thread::forget_cutoff(work);
    } else {
        steps.push(&["thread", "poll"]);
    }
    for args in steps {
        if healthy && ok {
            beat(main, work, log);
        }
        let mut command = Command::new(exe);
        command.args(args).current_dir(main);
        match run_within(&mut command, limit) {
            Ok(Some(status)) => ok &= status.success(),
            Ok(None) => {
                let _ = writeln!(
                    log,
                    "watch: {}: no answer after {} s, ended",
                    args.join(" "),
                    limit.as_secs()
                );
                return false;
            }
            Err(error) => {
                ok = false;
                let _ = writeln!(log, "watch: {}: {error}", args[0]);
            }
        }
    }
    if ok {
        beat(main, work, log);
    }
    ok
}

pub fn run(args: &[String]) {
    let fail = |message: String| -> ! {
        eprintln!("watch: {message}");
        exit(2)
    };
    let once = match args {
        [] => false,
        [flag] if flag == "--once" => true,
        _ => fail("usage: claude-hooks watch [--once]".to_owned()),
    };
    let common = pinned::common_dir(".").unwrap_or_else(|reason| fail(reason));
    let main = Path::new(&common).parent().unwrap_or(Path::new("/"));
    let work =
        agent_work(main).unwrap_or_else(|| fail("no state directory: set AGENT_WORK".to_owned()));
    let exe = std::env::current_exe().unwrap_or_else(|error| fail(error.to_string()));
    if let Err(error) = std::fs::create_dir_all(&work) {
        fail(format!("{}: {error}", work.display()))
    }
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let handler = forward as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // A signal the caller ignores stays ignored.
        unsafe {
            if libc::signal(signal, handler) == libc::SIG_IGN {
                libc::signal(signal, libc::SIG_IGN);
            }
        }
    }
    let pass = |healthy| {
        let log = &mut std::io::stderr();
        cycle(&exe, main, &work, LIMIT, healthy, log)
    };
    if once {
        // Not healthy: runs that keep failing must show as down.
        pass(false);
        return;
    }
    // Held for the whole run: a second watch finds it taken and leaves the first to it.
    let lock = std::fs::File::options()
        .create(true)
        .append(true)
        .open(work.join("watch.lock"))
        .unwrap_or_else(|error| fail(format!("watch.lock: {error}")));
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        exit(0)
    }
    // A new watch counts as healthy: a slow first cycle is not down.
    let mut healthy = true;
    loop {
        healthy = pass(healthy);
        std::thread::sleep(Duration::from_secs(cycle_secs(main)));
    }
}

#[cfg(test)]
mod tests {
    use super::{cycle, forward, run_within, GROUP};
    use std::fs;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    fn gone(pid: i32) -> bool {
        let found = unsafe { libc::kill(pid, 0) } == 0;
        !found && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }

    /// The temporary beat is written without following a link, under this process's own name,
    /// and removed when the write fails.
    #[test]
    fn a_beat_is_not_written_through_a_link_at_its_temporary_name() {
        let dir = folder("new-link");
        script(&dir, "merge-poll", "exit 0\n");
        script(&dir, "board", "exit 0\n");
        let target = dir.join("target");
        fs::write(&target, "kept\n").expect("write the target");
        fs::create_dir_all(dir.join("logs")).expect("create logs/");
        let link = dir.join(format!("logs/watch.beat.{}", std::process::id()));
        std::os::unix::fs::symlink(&target, &link).expect("plant the link");
        let (ok, log) = pass(&dir, 60, false);
        assert!(ok && log.contains("logs/watch.beat: "), "{log}");
        assert_eq!(fs::read_to_string(&target).expect("target"), "kept\n");
        assert!(!dir.join("logs/watch.beat").exists(), "no beat");
        assert!(fs::symlink_metadata(&link).is_err(), "the link is removed");
        fs::remove_dir_all(&dir).expect("remove the directory");
    }

    /// The signal is sent from the forked child, so it lands while `spawn` runs. The test runs
    /// itself again, for that process to die of it.
    #[test]
    fn a_stop_signal_during_the_spawn_ends_the_command_and_the_watch() {
        if let Ok(program) = std::env::var("WATCH_SPAWN_SIGNAL") {
            let handler = forward as extern "C" fn(libc::c_int) as libc::sighandler_t;
            unsafe { libc::signal(libc::SIGTERM, handler) };
            let mut command = Command::new(program);
            command.arg("30");
            unsafe {
                command.pre_exec(|| {
                    libc::kill(libc::getppid(), libc::SIGTERM);
                    // Time for the handler, on whichever thread, to run while `spawn` still does.
                    libc::sleep(1);
                    Ok(())
                });
            }
            let ended = run_within(&mut command, Duration::from_secs(60));
            // Reached only when the signal was lost.
            panic!(
                "still running, GROUP {:?}: {ended:?}",
                GROUP.load(Ordering::SeqCst)
            );
        }
        // The command that cannot start takes the error path of `spawn`.
        for program in ["sleep", "/nonexistent"] {
            let mut command = Command::new(std::env::current_exe().expect("the test binary"));
            command
                .args([
                    "--exact",
                    "watch::tests::a_stop_signal_during_the_spawn_ends_the_command_and_the_watch",
                ])
                .env("WATCH_SPAWN_SIGNAL", program);
            let started = Instant::now();
            // `sleep` holds stderr: the output ends only once it is gone too.
            let out = command.output().expect("run the test binary");
            assert_eq!(out.status.signal(), Some(libc::SIGTERM), "{program}");
            assert!(
                started.elapsed().as_secs() < 20,
                "{program}: sleep outlived"
            );
        }
    }

    /// An empty folder of the test's own, which is the main checkout and the state directory.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("watch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create the directory");
        dir
    }

    /// `/bin/sh` stands in for the binary: it runs the file the subcommand names.
    fn script(dir: &Path, name: &str, text: &str) {
        fs::write(dir.join(name), text).expect(name);
    }

    /// One pass in `dir`: whether it succeeded, and what it logged.
    fn pass(dir: &Path, limit: u64, healthy: bool) -> (bool, String) {
        let mut log = Vec::new();
        let limit = Duration::from_secs(limit);
        let ok = cycle(Path::new("/bin/sh"), dir, dir, limit, healthy, &mut log);
        (ok, String::from_utf8(log).expect("a UTF-8 log"))
    }

    #[test]
    fn ends_a_command_that_never_returns_with_all_it_started() {
        let dir = folder("limit");
        script(&dir, "merge-poll", "exit 0\n");
        script(
            &dir,
            "board",
            "export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1\n\
             export GIT_SSH_COMMAND='exec sh ssh.sh' GIT_SSH_VARIANT=simple\n\
             git ls-remote ssh://host.invalid/repo\n",
        );
        // One grandchild records a SIGTERM and one ignores it. Every sleep ends by itself, so a
        // broken kill cannot hang the test.
        script(
            &dir,
            "ssh.sh",
            "echo $$ > ssh.pid\necho $PPID > git.pid\n\
             sh -c 'trap \"echo > term.seen; exit\" TERM; sleep 30 & wait' &\n\
             sh -c 'trap \"\" TERM; echo $$ > grandchild.pid; exec sleep 30' &\n\
             exec sleep 30\n",
        );

        let started = Instant::now();
        let (ok, log) = pass(&dir, 5, false);
        assert_eq!(
            log,
            "watch: board --changes --append: no answer after 5 s, ended\n"
        );
        assert!(!ok, "a timeout is a failure");
        assert!(started.elapsed().as_secs() < 20, "the sleeps ran out");
        assert!(dir.join("term.seen").exists(), "SIGTERM comes first");
        assert!(
            !dir.join("logs/watch.beat").exists(),
            "no beat after a timeout"
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        for name in ["git.pid", "ssh.pid", "grandchild.pid"] {
            let text = fs::read_to_string(dir.join(name)).expect(name);
            let pid: i32 = text.trim().parse().expect(name);
            while !gone(pid) {
                assert!(Instant::now() < deadline, "{name} is still running");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        fs::remove_dir_all(&dir).expect("remove the directory");
    }

    #[test]
    fn a_healthy_watch_beats_before_each_command() {
        let dir = folder("healthy");
        // Each command records a beat it finds, and takes it away.
        for name in ["merge-poll", "board"] {
            let text =
                format!("[ -f logs/watch.beat ] && echo {name} >> seen\nrm -f logs/watch.beat\n");
            script(&dir, name, &text);
        }
        assert_eq!(pass(&dir, 60, false), (true, String::new()));
        assert!(!dir.join("seen").exists(), "no beat before a success");
        assert!(dir.join("logs/watch.beat").exists(), "a success beats");

        fs::remove_file(dir.join("logs/watch.beat")).expect("remove the beat");
        assert_eq!(pass(&dir, 60, true), (true, String::new()));
        let seen = fs::read_to_string(dir.join("seen")).expect("seen");
        assert_eq!(seen, "merge-poll\nboard\n");
        assert!(dir.join("logs/watch.beat").exists(), "a success beats");
        fs::remove_dir_all(&dir).expect("remove the directory");
    }

    #[test]
    fn a_failing_merge_poll_writes_no_beat() {
        let dir = folder("failed");
        script(&dir, "merge-poll", "rm -f logs/watch.beat\nexit 1\n");
        script(&dir, "board", "echo > board.ran\n");
        for healthy in [false, true] {
            assert_eq!(pass(&dir, 60, healthy), (false, String::new()));
            assert!(dir.join("board.ran").exists(), "the cycle goes on");
            assert!(!dir.join("logs/watch.beat").exists(), "healthy: {healthy}");
        }
        fs::remove_dir_all(&dir).expect("remove the directory");
    }

    #[test]
    fn a_merge_poll_past_the_limit_ends_the_cycle() {
        let dir = folder("timeout");
        script(&dir, "merge-poll", "exec sleep 30\n");
        script(&dir, "board", "echo > board.ran\n");
        let log = "watch: merge-poll: no answer after 1 s, ended\n";
        assert_eq!(pass(&dir, 1, false), (false, log.to_owned()));
        assert!(!dir.join("board.ran").exists(), "the cycle stops there");
        assert!(
            !dir.join("logs/watch.beat").exists(),
            "no beat after a timeout"
        );
        fs::remove_dir_all(&dir).expect("remove the directory");
    }

    #[test]
    fn a_cycle_polls_the_threads_only_with_approvers_and_else_forgets_the_cutoff() {
        let dir = folder("approvers");
        for name in ["app-token", "merge-poll", "board", "thread"] {
            script(&dir, name, &format!("echo {name} \"$@\" >> seen\n"));
        }
        fs::create_dir_all(dir.join(".claude")).expect("create .claude/");
        fs::create_dir_all(dir.join("logs/threads")).expect("create logs/");
        for (approvers, polled) in [("alice", true), ("", false)] {
            let profile = format!("GITHUB_APP_ID=\"9\"\nGITHUB_APPROVERS=\"{approvers}\"\n");
            fs::write(dir.join(".claude/project.env"), profile).expect("write project.env");
            fs::write(dir.join("logs/threads/since"), "alice\n").expect("write the cutoff");
            let _ = fs::remove_file(dir.join("seen"));
            assert_eq!(pass(&dir, 60, false), (true, String::new()));
            let seen = fs::read_to_string(dir.join("seen")).expect("seen");
            assert_eq!(seen.ends_with("thread poll\n"), polled, "{seen}");
            assert_eq!(dir.join("logs/threads/since").exists(), polled);
        }
        fs::remove_dir_all(&dir).expect("remove the directory");
    }
}
