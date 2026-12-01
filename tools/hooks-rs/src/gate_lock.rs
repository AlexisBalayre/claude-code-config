// kill, signal and the handler's cleanup have no safe std form.
#![allow(unsafe_code)]
use crate::common::{git, git_command, kill0, pin_repository, Config};
use std::ffi::CString;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{exit, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The files of one slot's lock. Each slot admits one command.
struct Slot {
    dir: String,
    pid_file: String,
    label_file: String,
}

impl Slot {
    /// Slots count from 1, and the first keeps the name `gate-lock`, so a binary that knows no
    /// slots shares it.
    fn new(common_dir: &str, number: usize) -> Slot {
        let dir = match number {
            1 => format!("{common_dir}/gate-lock"),
            _ => format!("{common_dir}/gate-lock.{number}"),
        };
        Slot {
            pid_file: format!("{dir}/pid"),
            label_file: format!("{dir}/label"),
            dir,
        }
    }
}

struct SlotPaths {
    pid: CString,
    label: CString,
    lock: CString,
}

struct Paths {
    entry: CString,
    slots: Vec<SlotPaths>,
    me: String,
}

// The signal handler reads these, so they are built once, before it is installed.
static PATHS: OnceLock<Paths> = OnceLock::new();
/// The number of the slot this process holds, 0 for none.
static HOLDING: AtomicUsize = AtomicUsize::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn mtime(path: &str) -> i64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or_else(now, |d| d.as_secs() as i64)
}

fn read(path: &str) -> Option<String> {
    Some(
        fs::read_to_string(path)
            .ok()?
            .trim_end_matches('\n')
            .to_owned(),
    )
}

// A sandboxed waiter may not signal a holder outside its own sandbox, so kill fails with EPERM
// on a live pid. A dead holder's pid reused by a root or other-user process fails the same way,
// so EPERM counts as alive only for 2 h, well past a verify run on a loaded machine.
fn alive(pid: &str, pid_file: &str) -> bool {
    match kill0(pid) {
        0 => true,
        libc::EPERM => now() - mtime(pid_file) < 7200,
        _ => false,
    }
}

/// Counts the live waiters queued before `me`, removing the dead ones' entries. A waiter touches
/// its entry on every poll, so a stale entry is dead whatever kill says.
fn count_ahead(queue: &str, me: &str) -> usize {
    let number = |s: Option<&str>| s.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let mut entries: Vec<String> = fs::read_dir(queue)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort_by_cached_key(|name| {
        let mut parts = name.splitn(2, '-');
        (number(parts.next()), number(parts.next()), name.clone())
    });
    let mut ahead = 0;
    for name in entries.iter().take_while(|name| *name != me) {
        let path = format!("{queue}/{name}");
        let pid = name.split_once('-').map_or(name.as_str(), |(_, pid)| pid);
        if now() - mtime(&path) <= 60 && matches!(kill0(pid), 0 | libc::EPERM) {
            ahead += 1;
        } else {
            let _ = fs::remove_file(&path);
        }
    }
    ahead
}

// Runs inside the signal handler too, hence libc calls on prebuilt strings and no allocation.
// Releases only a lock this process still holds: two waiters taking over one dead holder can
// race, and the loser must not delete the winner's lock on its way out.
fn cleanup() {
    let Some(paths) = PATHS.get() else { return };
    unsafe {
        libc::unlink(paths.entry.as_ptr());
        let held = HOLDING.load(Ordering::SeqCst).checked_sub(1);
        let Some(slot) = held.and_then(|index| paths.slots.get(index)) else {
            return;
        };
        let mut buf = [0u8; 32];
        let fd = libc::open(slot.pid.as_ptr(), libc::O_RDONLY);
        if fd < 0 {
            return;
        }
        let n = libc::read(fd, buf.as_mut_ptr().cast(), buf.len());
        libc::close(fd);
        let holder = &buf[..n.max(0) as usize];
        if holder.strip_suffix(b"\n").unwrap_or(holder) == paths.me.as_bytes() {
            libc::unlink(slot.pid.as_ptr());
            libc::unlink(slot.label.as_ptr());
            libc::rmdir(slot.lock.as_ptr());
        }
    }
}

extern "C" fn on_signal(sig: libc::c_int) {
    // Ctrl-C reaches the locked command too, and the lock stays until that command has ended, as
    // a shell waits for its foreground child. Ignoring the signal would do it, but the command
    // would inherit that.
    if sig == libc::SIGINT && RUNNING.load(Ordering::SeqCst) {
        INTERRUPTED.store(true, Ordering::SeqCst);
        return;
    }
    cleanup();
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

const MAX_SLOTS: usize = 64;

/// `GATE_SLOTS`, how many commands one lock runs at once; 1 when it is empty.
pub fn slots(config: &Config) -> Result<usize, String> {
    let value = config.get("GATE_SLOTS");
    if value.is_empty() {
        return Ok(1);
    }
    let number = value.parse().ok();
    number
        .filter(|n| (1..=MAX_SLOTS).contains(n))
        .ok_or_else(|| {
            format!("GATE_SLOTS must be a number from 1 to {MAX_SLOTS}, or empty (got '{value}')")
        })
}

/// The slot of the lock this process runs under, as `hold` told it; the first outside any.
pub fn held_slot() -> usize {
    let number = std::env::var("GATE_SLOT").ok().and_then(|n| n.parse().ok());
    number.unwrap_or(1)
}

/// Clear the lock a dead or killed holder left in `slot`, and say whether it did.
fn clear_stale(slot: &Slot) -> bool {
    let holder = read(&slot.pid_file).unwrap_or_default();
    if holder.is_empty() {
        // No pid for over a minute: a holder killed between mkdir and the pid write, or between
        // the release's unlink and rmdir.
        if now() - mtime(&slot.dir) <= 60 {
            return false;
        }
        eprintln!("gate-lock: clearing an empty lock left by a killed holder");
    } else {
        // Re-read before clearing: the holder may have released and another run taken it.
        if alive(&holder, &slot.pid_file) || read(&slot.pid_file).as_deref() != Some(&holder) {
            return false;
        }
        let label = read(&slot.label_file).unwrap_or_default();
        eprintln!("gate-lock: taking over the stale lock of pid {holder} ({label})");
        let _ = fs::remove_file(&slot.pid_file);
    }
    let _ = fs::remove_file(&slot.label_file);
    let _ = fs::remove_dir(&slot.dir);
    true
}

pub fn run(args: &[String]) {
    pin_repository("gate-lock");
    let common_dir = git_command()
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .stderr(Stdio::inherit())
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .trim_end_matches('\n')
                .to_owned()
        })
        .unwrap_or_default();
    // A detached HEAD has no branch: name it by its short sha.
    let label = std::env::var("GATE_LOCK_LABEL")
        .ok()
        .filter(|label| !label.is_empty())
        .or_else(|| git(".", &["branch", "--show-current"]).filter(|branch| !branch.is_empty()))
        .or_else(|| git(".", &["rev-parse", "--short", "HEAD"]))
        .unwrap_or_default();
    // The main checkout's file, so that every caller of the lock counts the same slots.
    let main = Path::new(&common_dir).parent().unwrap_or(Path::new(""));
    let count = slots(&Config::load(main)).unwrap_or_else(|reason| {
        eprintln!("gate-lock: {reason}");
        exit(2)
    });
    hold(&common_dir, count, label, args)
}

/// Run `args` under one of the `count` slots of the gate lock of the repository `common_dir`,
/// and exit with its status.
pub fn hold(common_dir: &str, count: usize, label: String, args: &[String]) -> ! {
    let lock = Slot::new(common_dir, 1).dir;
    let c = |s: &str| CString::new(s).unwrap_or_default();
    // Every mkdir failure below reads as contention, so a lock that can never be made (git older
    // than 2.31 prints --path-format back, an unwritable .git) would wait forever.
    if unsafe { libc::access(c(common_dir).as_ptr(), libc::W_OK) } != 0 {
        eprintln!("gate-lock: cannot create {lock}");
        exit(1);
    }
    // A command run under the lock (verify inside a held lock, any nested gate-lock call) passes
    // straight through. A leaked GATE_LOCK_HELD only counts while its pid is alive and is the
    // holder of the slot GATE_SLOT names, so it cannot skip the queue. That slot may be past
    // `count`, which a caller can read from another project.env.
    let held = std::env::var("GATE_LOCK_HELD").unwrap_or_default();
    let held_pid_file = Slot::new(common_dir, held_slot()).pid_file;
    if !held.is_empty()
        && !args.is_empty()
        && read(&held_pid_file).as_deref() == Some(&held)
        && alive(&held, &held_pid_file)
    {
        let err = Command::new(&args[0]).args(&args[1..]).exec();
        eprintln!("gate-lock: exec: {}: {err}", args[0]);
        exit(1);
    }

    let queue = format!("{lock}.queue");
    if let Err(err) = fs::create_dir_all(&queue) {
        eprintln!("gate-lock: {queue}: {err}");
        exit(1);
    }
    let me = std::process::id().to_string();
    // Seconds: arrivals within one second queue by pid.
    let entry_name = format!("{}-{me}", now());
    let entry = format!("{queue}/{entry_name}");
    let slots: Vec<Slot> = (1..=count)
        .map(|number| Slot::new(common_dir, number))
        .collect();
    let paths = slots.iter().map(|slot| SlotPaths {
        pid: c(&slot.pid_file),
        label: c(&slot.label_file),
        lock: c(&slot.dir),
    });
    let _ = PATHS.set(Paths {
        entry: c(&entry),
        slots: paths.collect(),
        me: me.clone(),
    });
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // A signal the caller ignores stays ignored, as a shell trap leaves it.
        unsafe {
            if libc::signal(
                sig,
                on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t,
            ) == libc::SIG_IGN
            {
                libc::signal(sig, libc::SIG_IGN);
            }
        }
    }

    let mut last_notice = 0;
    let number = loop {
        let _ = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&entry)
            .and_then(|file| file.set_modified(SystemTime::now()));
        let ahead = count_ahead(&queue, &entry_name);
        // Only the head takes a slot, so slots go in arrival order. The pid write is part of the
        // acquire: it fails when a waiter cleared the fresh lock as empty. The label goes in
        // first, so a waiter that reads the pid finds the label too.
        let free = slots.iter().position(|slot| {
            ahead == 0
                && fs::create_dir(&slot.dir).is_ok()
                && fs::write(&slot.label_file, format!("{label}\n")).is_ok()
                && fs::write(&slot.pid_file, format!("{me}\n")).is_ok()
        });
        if let Some(index) = free {
            break index + 1;
        }
        // Only the head clears a lock, so no waiter behind it can clear the lock the head just
        // took.
        if ahead == 0 && slots.iter().any(clear_stale) {
            continue;
        }
        let now = now();
        // The notice names the longest-held slot: a hung holder ends up there.
        let oldest = slots
            .iter()
            .filter_map(|slot| {
                let holder = read(&slot.pid_file).filter(|holder| !holder.is_empty())?;
                Some((mtime(&slot.pid_file), holder, slot))
            })
            .min_by_key(|(since, ..)| *since);
        if let Some((since, holder, slot)) = oldest.filter(|_| now - last_notice >= 60) {
            let name = read(&slot.label_file).unwrap_or_else(|| format!("pid {holder}"));
            // A holder that released since its pid was read took its label and pid file with it,
            // which would print its pid and a negative hold: retry the acquire instead.
            if read(&slot.pid_file).as_deref() != Some(&holder) {
                continue;
            }
            let held = now - since;
            eprintln!(
                "gate-lock: waiting for {name} (held {}m{}s, queue position {})",
                held / 60,
                held % 60,
                ahead + 1
            );
            // Past a normal run's length the holder may be hung, or a pid reused by a live process.
            if held > 1800 {
                let user = Command::new("ps")
                    .args(["-o", "user=", "-p", &holder])
                    .output()
                    .ok()
                    .filter(|out| out.status.success())
                    .map_or("unknown".into(), |out| {
                        String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
                    });
                eprintln!("gate-lock: pid {holder} (user {user}) holds the lock; if it runs no gate, rm -rf {}", slot.dir);
            }
            last_notice = now;
        }
        std::thread::sleep(Duration::from_secs(2));
    };
    HOLDING.store(number, Ordering::SeqCst);
    let _ = fs::remove_file(&entry);

    RUNNING.store(true, Ordering::SeqCst);
    let code = match args.split_first() {
        None => 0,
        Some((command, rest)) => match Command::new(command)
            .args(rest)
            .env("GATE_LOCK_HELD", &me)
            .env("GATE_SLOT", number.to_string())
            .status()
        {
            Ok(status) => {
                // An interrupt that killed the command ends this run the same way, so a calling
                // shell stops too. A command that handled it gives its own status.
                if INTERRUPTED.load(Ordering::SeqCst) && status.signal() == Some(libc::SIGINT) {
                    RUNNING.store(false, Ordering::SeqCst);
                    on_signal(libc::SIGINT);
                }
                status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                eprintln!("gate-lock: {command}: command not found");
                127
            }
            Err(err) => {
                eprintln!("gate-lock: {command}: {err}");
                126
            }
        },
    };
    cleanup();
    exit(code);
}
