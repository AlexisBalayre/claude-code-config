// flock has no safe std form.
#![allow(unsafe_code)]
//! `watch [--once]`: the lead's watch, run in the `watch` window of the workers' tmux session.
//! Each cycle it runs `merge-poll` and `board --changes` as the lead would, and appends what
//! they report to `lead-inbox.txt`; `verify-queue run` appends its own results. It takes no
//! other action.

use crate::common::{agent_work, write_nofollow, Config};
use crate::pinned;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{exit, Command};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
    // `--append` has board write the lines to the inbox itself, before it moves its record: a
    // line the record has passed is then always in the inbox.
    match run(&["board", "--changes", "--append"]) {
        Ok(out) if out.status.success() => {}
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
    let line = format!("{} {}\n", now(), cycle_secs(main));
    if let Err(error) = write_nofollow(&beat, line.as_bytes()) {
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
        std::thread::sleep(Duration::from_secs(cycle_secs(main)));
    }
}
