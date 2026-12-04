// killpg and the signal handler have no safe std form.
#![allow(unsafe_code)]
//! `verify-queue add|drop|list|run`: the lead's heads waiting for `verify <head>`, kept in
//! `verify-queue/` of the state directory, which no worker can write. `run` keeps up to
//! `GATE_SLOTS` verifies going.

use crate::common::{ensure_dir, kill0};
use crate::gate_lock;
use crate::lead_store::Lead;
use crate::ready_check::sha7;
use std::collections::{HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

const USAGE: &str = "usage: claude-hooks verify-queue add <head>... | drop <head> | list | run";

fn refuse(message: &str) -> ! {
    eprintln!("verify-queue: {message}");
    exit(2)
}

fn full_id(head: &str) -> &str {
    if head.len() != 40 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        refuse("name each head by its full commit id")
    }
    head
}

fn read_queue(file: &Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// Rewrite the queue through a temporary file, so a reader never sees half of it. Two writers at
/// once can lose an update; the lead is one session.
fn write_queue(file: &Path, heads: &[String]) {
    let tmp = file.with_extension("tmp");
    let text = heads.join("\n") + if heads.is_empty() { "" } else { "\n" };
    if let Err(err) = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, file)) {
        refuse(&format!("{}: {err}", file.display()))
    }
}

pub fn run(args: &[String]) {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let lead = Lead::new("verify-queue");
    let dir = lead.work.join("verify-queue");
    if let Err(err) = ensure_dir(&dir) {
        refuse(&format!("{}: {err}", dir.display()))
    }
    let file = dir.join("queue");
    match args.as_slice() {
        ["add", heads @ ..] if !heads.is_empty() => {
            let heads: Vec<&str> = heads.iter().map(|head| full_id(head)).collect();
            let mut queue = read_queue(&file);
            for head in heads {
                if !queue.iter().any(|queued| queued == head) {
                    queue.push(head.to_owned());
                }
            }
            write_queue(&file, &queue);
        }
        ["drop", head] => {
            let mut queue = read_queue(&file);
            queue.retain(|queued| queued != full_id(head));
            write_queue(&file, &queue);
        }
        ["list"] => read_queue(&file).iter().for_each(|head| println!("{head}")),
        ["run"] => {
            let slots = gate_lock::slots(&lead.config).unwrap_or_else(|reason| refuse(&reason));
            drain(&dir, &file, slots)
        }
        _ => refuse(USAGE),
    }
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// Take the runner lock, a directory holding the runner's pid. A holder that is gone loses it.
fn lock(dir: &Path) -> PathBuf {
    let held = dir.join("runner");
    for _ in 0..2 {
        if std::fs::create_dir(&held).is_ok() {
            if std::fs::write(held.join("pid"), std::process::id().to_string()).is_err() {
                refuse(&format!("{}: cannot take the lock", held.display()))
            }
            return held;
        }
        let pid = std::fs::read_to_string(held.join("pid")).unwrap_or_default();
        if matches!(kill0(pid.trim()), 0 | libc::EPERM) {
            refuse(&format!("a run is already going (pid {})", pid.trim()))
        }
        let _ = std::fs::remove_file(held.join("pid"));
        let _ = std::fs::remove_dir(&held);
    }
    refuse(&format!("{}: cannot take the lock", held.display()))
}

/// The verdict line of one verify: the first `verify: ` line of stdout (green) or stderr (red).
fn verdict(green: bool, stdout: &[u8], stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(if green { stdout } else { stderr });
    text.lines()
        .find(|line| line.starts_with("verify: "))
        .map_or_else(
            || {
                if green {
                    "verify: green"
                } else {
                    "verify: red"
                }
                .to_owned()
            },
            String::from,
        )
}

fn kill_group(pid: i32) {
    unsafe { libc::killpg(pid, libc::SIGTERM) };
}

/// Run the queue until nothing is left to start or running. Exit 1 when a head was red.
fn drain(dir: &Path, file: &Path, slots: usize) -> ! {
    let held = lock(dir);
    unsafe {
        libc::signal(libc::SIGINT, on_signal as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as libc::sighandler_t);
    }
    let Ok(exe) = std::env::current_exe() else {
        exit(1)
    };
    let (sender, receiver) = channel();
    // Group id of each running head's verify; `dropped` ones are told to stop and wait for it.
    let mut running: HashMap<String, i32> = HashMap::new();
    let mut started = HashSet::new();
    let mut dropped = HashSet::new();
    let mut red = false;
    let code = loop {
        if STOP.load(Ordering::SeqCst) {
            running.values().for_each(|&pid| kill_group(pid));
            break 130;
        }
        let queue = read_queue(file);
        for (head, &pid) in &running {
            if !queue.contains(head) && dropped.insert(head.clone()) {
                kill_group(pid);
            }
        }
        for head in &queue {
            if started.contains(head) {
                continue;
            }
            if running.len() >= slots {
                break;
            }
            let child = Command::new(&exe)
                .args(["verify", head])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .process_group(0)
                .spawn();
            let Ok(child) = child else {
                eprintln!("{}: verify: red: could not start", sha7(head));
                red = true;
                started.insert(head.clone());
                continue;
            };
            started.insert(head.clone());
            running.insert(head.clone(), child.id() as i32);
            let (sender, head) = (sender.clone(), head.clone());
            std::thread::spawn(move || {
                let _ = sender.send((head, child.wait_with_output()));
            });
        }
        if running.is_empty() {
            break i32::from(red);
        }
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok((head, output)) => {
                running.remove(&head);
                if dropped.contains(&head) {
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
                let mut queue = read_queue(file);
                queue.retain(|queued| *queued != head);
                write_queue(file, &queue);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break 1,
        }
    };
    let _ = std::fs::remove_file(held.join("pid"));
    let _ = std::fs::remove_dir(&held);
    exit(code)
}
