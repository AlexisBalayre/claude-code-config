// flock, setsid and signals have no safe std form.
#![allow(unsafe_code)]
//! `watch [--once]`: the lead's watch, run in the `watch` window of the workers' tmux session.
//! Each cycle it runs `merge-poll` and `board --changes` as the lead would, and appends what
//! they report to `lead-inbox.txt`; `verify-queue run` appends its own results. It takes no
//! other action.

use crate::common::{agent_work, write_nofollow, Config};
use crate::pinned;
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

/// The process group of the command that is running, or 0.
static GROUP: AtomicI32 = AtomicI32::new(0);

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

/// Whether the watch has gone quiet: no beat in `watch.beat`, or one older than three cycles.
/// The beat is `<time> <secs>`: the cycle length is the writer's own, so no environment splits
/// the writer from its readers; a beat without one falls back to `cycle_secs`.
pub fn down(main: &Path, work: &Path) -> bool {
    let text = std::fs::read_to_string(work.join("watch.beat")).unwrap_or_default();
    let mut parts = text.split_whitespace();
    let Some(beat) = parts.next().and_then(|time| time.parse::<u64>().ok()) else {
        return true;
    };
    let secs = parts
        .next()
        .and_then(|secs| secs.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or_else(|| cycle_secs(main));
    now().saturating_sub(beat) > 3 * secs
}

/// Send the signal on to the running command's group, then die of it: the command has a session
/// of its own, so the terminal's signals and a killed window reach only the watch.
extern "C" fn forward(signal: libc::c_int) {
    let group = GROUP.load(Ordering::SeqCst);
    unsafe {
        if group > 0 {
            libc::kill(-group, signal);
        }
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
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
    let mut child = command.spawn()?;
    let group = child.id() as i32;
    GROUP.store(group, Ordering::SeqCst);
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

/// One pass: what `merge-poll` appends itself, and each line `board --changes` prints. The beat
/// is written only when both commands succeeded, so a watch that fails every cycle shows as down.
/// A command past `limit` ends the pass.
fn cycle(exe: &Path, main: &Path, work: &Path, limit: Duration, log: &mut dyn Write) {
    let mut ok = true;
    // `--append` has board write the lines to the inbox itself, before it moves its record: a
    // line the record has passed is then always in the inbox.
    for args in [&["merge-poll"][..], &["board", "--changes", "--append"]] {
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
                return;
            }
            Err(error) => {
                ok = false;
                let _ = writeln!(log, "watch: {}: {error}", args[0]);
            }
        }
    }
    if !ok {
        return;
    }
    let beat = work.join("watch.beat");
    let line = format!("{} {}\n", now(), cycle_secs(main));
    if let Err(error) = write_nofollow(&beat, line.as_bytes()) {
        let _ = writeln!(log, "watch: {}: {error}", beat.display());
    }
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
    let pass = || cycle(&exe, main, &work, LIMIT, &mut std::io::stderr());
    if once {
        return pass();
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
    loop {
        pass();
        std::thread::sleep(Duration::from_secs(cycle_secs(main)));
    }
}

#[cfg(test)]
mod tests {
    use super::cycle;
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn gone(pid: i32) -> bool {
        let found = unsafe { libc::kill(pid, 0) } == 0;
        !found && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }

    #[test]
    fn ends_a_command_that_never_returns_with_all_it_started() {
        let dir = std::env::temp_dir().join(format!("watch-limit-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create the directory");
        let write = |name: &str, text: &str| fs::write(dir.join(name), text).expect(name);
        // `/bin/sh` stands in for the binary: it runs the file the subcommand names.
        write("merge-poll", "exit 0\n");
        write(
            "board",
            "export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1\n\
             export GIT_SSH_COMMAND='exec sh ssh.sh' GIT_SSH_VARIANT=simple\n\
             git ls-remote ssh://host.invalid/repo\n",
        );
        // One grandchild records a SIGTERM and one ignores it. Every sleep ends by itself, so a
        // broken kill cannot hang the test.
        write(
            "ssh.sh",
            "echo $$ > ssh.pid\necho $PPID > git.pid\n\
             sh -c 'trap \"echo > term.seen; exit\" TERM; sleep 30 & wait' &\n\
             sh -c 'trap \"\" TERM; echo $$ > grandchild.pid; exec sleep 30' &\n\
             exec sleep 30\n",
        );
        let run = |limit| {
            let mut log = Vec::new();
            let limit = Duration::from_secs(limit);
            cycle(Path::new("/bin/sh"), &dir, &dir, limit, &mut log);
            String::from_utf8(log).expect("a UTF-8 log")
        };

        let started = Instant::now();
        assert_eq!(
            run(5),
            "watch: board --changes --append: no answer after 5 s, ended\n"
        );
        assert!(started.elapsed().as_secs() < 20, "the sleeps ran out");
        assert!(dir.join("term.seen").exists(), "SIGTERM comes first");
        assert!(!dir.join("watch.beat").exists(), "no beat after a timeout");
        let deadline = Instant::now() + Duration::from_secs(10);
        for name in ["git.pid", "ssh.pid", "grandchild.pid"] {
            let text = fs::read_to_string(dir.join(name)).expect(name);
            let pid: i32 = text.trim().parse().expect(name);
            while !gone(pid) {
                assert!(Instant::now() < deadline, "{name} is still running");
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        write("board", "exit 0\n");
        assert_eq!(run(60), "");
        assert!(dir.join("watch.beat").exists(), "the next cycle beats");
        fs::remove_dir_all(&dir).expect("remove the directory");
    }
}
