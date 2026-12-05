// flock has no safe std form.
#![allow(unsafe_code)]
//! `watch [--once]`: the lead's watch, run in the `watch` window of the workers' tmux session.
//! Each cycle it runs `merge-poll` and `board --changes` as the lead would, and appends what
//! they report to `lead-inbox.txt`; `verify-queue run` appends its own results. It takes no
//! other action.

use crate::common::{agent_work, append_inbox, write_nofollow};
use crate::pinned;
use crate::ready_check::clean;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{exit, Command};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn cycle_secs() -> u64 {
    std::env::var("WATCH_SECS")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(60)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether the watch has gone quiet: no beat in `watch.beat`, or one older than three cycles.
pub fn down(work: &Path) -> bool {
    std::fs::read_to_string(work.join("watch.beat"))
        .ok()
        .and_then(|beat| beat.trim().parse::<u64>().ok())
        .is_none_or(|beat| now().saturating_sub(beat) > 3 * cycle_secs())
}

/// One pass: what `merge-poll` appends itself, and each line `board --changes` prints. The beat
/// is written only when both commands succeeded, so a watch that fails every cycle shows as down.
fn cycle(exe: &Path, main: &Path, work: &Path) {
    let run = |args: &[&str]| Command::new(exe).args(args).current_dir(main).output();
    let mut ok = true;
    match run(&["merge-poll"]) {
        Ok(out) if !out.status.success() => {
            ok = false;
            eprint!("{}", String::from_utf8_lossy(&out.stderr));
        }
        Err(error) => {
            ok = false;
            eprintln!("watch: merge-poll: {error}");
        }
        _ => {}
    }
    match run(&["board", "--changes"]) {
        Ok(out) if out.status.success() => {
            let lines: String = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|line| clean(line) + "\n")
                .collect();
            if !lines.is_empty() {
                if let Err(error) = append_inbox(work, &lines) {
                    ok = false;
                    eprintln!("watch: lead-inbox.txt: {error}");
                }
            }
        }
        Ok(out) => {
            ok = false;
            eprint!("{}", String::from_utf8_lossy(&out.stderr));
        }
        Err(error) => {
            ok = false;
            eprintln!("watch: board: {error}");
        }
    }
    if !ok {
        return;
    }
    let beat = work.join("watch.beat");
    if let Err(error) = write_nofollow(&beat, format!("{}\n", now()).as_bytes()) {
        eprintln!("watch: {}: {error}", beat.display());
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
    if once {
        return cycle(&exe, main, &work);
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
        cycle(&exe, main, &work);
        std::thread::sleep(Duration::from_secs(cycle_secs()));
    }
}
