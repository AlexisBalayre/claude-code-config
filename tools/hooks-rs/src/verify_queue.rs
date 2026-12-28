// killpg and the signal handler have no safe std form.
#![allow(unsafe_code)]
//! `verify-queue add|drop|list|run`: the lead's heads waiting for `verify <head>`, kept in
//! `verify-queue/` of the state directory, which no worker can write. `run` keeps up to
//! `GATE_SLOTS` verifies going.

use crate::common::{append_inbox, ensure_dir, Config};
use crate::gate_lock;
use crate::lead_store::anchored;
use crate::ready_check::{clean, sha7};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{exit, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

const USAGE: &str = "usage: claude-hooks verify-queue add <head>... | drop <head> | list | run";

fn refuse(message: &str) -> ! {
    eprintln!("verify-queue: {message}");
    exit(2)
}

fn is_head(name: &str) -> bool {
    name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn full_id(head: &str) -> &str {
    if !is_head(head) {
        refuse("name each head by its full commit id")
    }
    head
}

/// The queued heads, oldest first. The queue is a folder with one empty file a head, so `add`,
/// `drop` and the runner each touch only their own head's file and no write can undo another.
fn read_queue(queue: &Path) -> Vec<String> {
    let mut found: Vec<_> = std::fs::read_dir(queue)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let modified = entry.metadata().and_then(|meta| meta.modified()).ok()?;
            is_head(&name).then_some((modified, name))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, name)| name).collect()
}

pub fn run(args: &[String]) {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (main, work) = anchored("verify-queue");
    let dir = work.join("verify-queue");
    let queue = dir.join("queue");
    let made = std::fs::create_dir_all(&work)
        .and_then(|()| ensure_dir(&dir))
        .and_then(|()| ensure_dir(&queue));
    if let Err(err) = made {
        refuse(&format!("{}: {err}", queue.display()))
    }
    match args.as_slice() {
        ["add", heads @ ..] if !heads.is_empty() => {
            let heads: Vec<&str> = heads.iter().map(|head| full_id(head)).collect();
            for head in heads {
                let made = std::fs::File::options()
                    .write(true)
                    .create_new(true)
                    .open(queue.join(head));
                if made.is_err_and(|err| err.kind() != ErrorKind::AlreadyExists) {
                    refuse(&format!("{}: cannot queue {head}", queue.display()))
                }
            }
        }
        ["drop", head] => {
            if let Err(err) = std::fs::remove_file(queue.join(full_id(head))) {
                if err.kind() != ErrorKind::NotFound {
                    refuse(&format!("{}: cannot drop {head}", queue.display()))
                }
            }
        }
        ["list"] => read_queue(&queue)
            .iter()
            .for_each(|head| println!("{head}")),
        ["run"] => {
            // Read here alone: `list`, `add` and `drop` work whatever the profile holds.
            let config = Config::load(&main);
            let slots = gate_lock::slots(&config).unwrap_or_else(|reason| refuse(&reason));
            drain(&dir, &queue, slots)
        }
        _ => refuse(USAGE),
    }
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// Take the runner lock: an exclusive `flock` on `runner.lock`, held by the returned file for the
/// whole run. The kernel drops it when the runner ends, however it ends, so no lock is stale.
/// Rust opens the file close-on-exec, so no verify child keeps the lock past the runner.
fn lock(dir: &Path) -> File {
    let path = dir.join("runner.lock");
    let opened = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path);
    let Ok(mut file) = opened else {
        refuse(&format!("{}: cannot open the lock", path.display()))
    };
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        if std::io::Error::last_os_error().kind() != ErrorKind::WouldBlock {
            refuse(&format!("{}: cannot take the lock", path.display()))
        }
        let mut pid = String::new();
        let _ = file.read_to_string(&mut pid);
        let pid = pid.trim();
        refuse(&format!(
            "a run is already going (pid {})",
            if pid.is_empty() { "unknown" } else { pid }
        ))
    }
    let written = file
        .set_len(0)
        .and_then(|()| file.write_all(std::process::id().to_string().as_bytes()));
    if written.is_err() {
        refuse(&format!("{}: cannot write the pid", path.display()))
    }
    file
}

/// The verdict line of one verify: the first `verify: ` line of stdout (green) or stderr (red).
fn verdict(green: bool, stdout: &[u8], stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(if green { stdout } else { stderr });
    let line = text.lines().find(|line| line.starts_with("verify: "));
    line.unwrap_or(if green {
        "verify: green"
    } else {
        "verify: red"
    })
    .to_owned()
}

/// Append a head's result to the lead's inbox, so a lead that is not reading this run's output
/// still gets it. `dir` is `verify-queue/` of the state directory.
fn report(dir: &Path, head: &str, green: bool, line: &str) {
    let Some(work) = dir.parent() else { return };
    let word = if green { "green" } else { "red" };
    // The verdict line can hold text the branch's own checks printed: cap it.
    let line: String = line.chars().take(200).collect();
    let text = clean(&format!("VERIFY {} {word} {line}", sha7(head))) + "\n";
    if let Err(error) = append_inbox(work, &text) {
        eprintln!("verify-queue: lead-inbox.txt: {error}");
    }
}

fn kill_group(pid: i32) {
    unsafe { libc::killpg(pid, libc::SIGTERM) };
}

/// Run the queue until nothing is left to start or running. Exit 1 when a head was red.
fn drain(dir: &Path, queue: &Path, slots: usize) -> ! {
    let _lock = lock(dir);
    unsafe {
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(sig, on_signal as libc::sighandler_t);
        }
    }
    let Ok(exe) = std::env::current_exe() else {
        exit(1)
    };
    let (sender, receiver) = channel();
    // The group id of each running head's verify. A `dropped` one has been told to stop, and
    // holds its slot until its result comes in and is discarded.
    let mut running: HashMap<String, i32> = HashMap::new();
    let mut dropped = HashSet::new();
    let mut red = false;
    let code = loop {
        if STOP.load(Ordering::SeqCst) {
            running.values().for_each(|&pid| kill_group(pid));
            break 130;
        }
        let queued = read_queue(queue);
        for (head, &pid) in &running {
            if !queued.contains(head) && dropped.insert(head.clone()) {
                kill_group(pid);
            }
        }
        for head in &queued {
            if running.len() >= slots {
                break;
            }
            if running.contains_key(head) {
                continue;
            }
            let child = Command::new(&exe)
                .args(["verify", head])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .process_group(0)
                .spawn();
            let Ok(child) = child else {
                println!("{}: verify: red: could not start", sha7(head));
                report(dir, head, false, "verify: red: could not start");
                let _ = std::fs::remove_file(queue.join(head));
                red = true;
                continue;
            };
            running.insert(head.clone(), child.id() as i32);
            let (sender, head) = (sender.clone(), head.clone());
            std::thread::spawn(move || {
                let _ = sender.send((head, child.wait_with_output()));
            });
        }
        if running.is_empty() {
            break i32::from(red);
        }
        if let Ok((head, output)) = receiver.recv_timeout(Duration::from_millis(200)) {
            running.remove(&head);
            // A drop since the last poll counts too: its file is gone.
            if dropped.remove(&head) || !queue.join(&head).exists() {
                continue;
            }
            let (green, line) = match output {
                Ok(out) => (
                    out.status.success(),
                    verdict(out.status.success(), &out.stdout, &out.stderr),
                ),
                Err(_) => (false, "verify: red".to_owned()),
            };
            red |= !green;
            println!("{}: {line}", sha7(&head));
            report(dir, &head, green, &line);
            let _ = std::fs::remove_file(queue.join(&head));
        }
    };
    exit(code)
}
