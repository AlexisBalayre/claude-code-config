// kill, signal and the handler's cleanup have no safe std form.
#![allow(unsafe_code)]
use crate::common::{git, git_command, kill0, pin_repository, Config};
use crate::nofollow::{open_at, Dir, Plain};
use crate::plugin_export::shown;
use std::ffi::{CStr, CString};
use std::io::ErrorKind;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{exit, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The directory of one slot's lock, holding its `pid` and `label`. Each slot admits one command.
struct Slot {
    name: String,
}

impl Slot {
    /// Slots count from 1, and the first keeps the name `gate-lock`, so a binary that knows no
    /// slots shares it.
    fn new(number: usize) -> Slot {
        let name = match number {
            1 => "gate-lock".to_owned(),
            _ => format!("gate-lock.{number}"),
        };
        Slot { name }
    }

    /// What the lock in this slot holds, None when the slot is free.
    fn inspect(&self, root: &Dir) -> Result<Option<Lock>, String> {
        let Some(dir) = root.dir(&self.name)? else {
            return Ok(None);
        };
        // The label first: a holder writes it before its pid.
        let label = dir.read("label")?;
        let pid = dir.read("pid")?;
        Ok(Some(Lock { dir, pid, label }))
    }
}

struct Lock {
    dir: Dir,
    pid: Option<Plain>,
    label: Option<Plain>,
}

impl Lock {
    fn holder(&self) -> &str {
        self.pid.as_ref().map_or("", |pid| &pid.text)
    }
}

const QUEUE: &str = "gate-lock.queue";
const QUEUE_C: &CStr = c"gate-lock.queue";

/// What the release needs: names under the common git directory, open as `root`.
struct Paths {
    root: Dir,
    entry: CString,
    slots: Vec<CString>,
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

// A sandboxed waiter may not signal a holder outside its own sandbox, so kill fails with EPERM
// on a live pid. A dead holder's pid reused by a root or other-user process fails the same way,
// so EPERM counts as alive only for 2 h, well past a verify run on a loaded machine.
fn alive(pid: &str, since: i64) -> bool {
    match kill0(pid) {
        0 => true,
        libc::EPERM => now() - since < 7200,
        _ => false,
    }
}

/// The queue directory, made when it is missing.
fn open_queue(root: &Dir) -> Result<Dir, String> {
    let made = root.mkdir(QUEUE);
    root.dir(QUEUE)?.ok_or_else(|| {
        let reason = made.err().map_or("removed".into(), |err| err.to_string());
        format!("{}: {reason}", root.path(QUEUE))
    })
}

/// Counts the live waiters queued before `me`, removing the dead ones' entries. A waiter touches
/// its entry on every poll, so a stale entry is dead whatever kill says.
fn count_ahead(queue: &Dir, me: &str) -> Result<usize, String> {
    let number = |s: Option<&str>| s.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let mut entries = queue.names();
    entries.sort_by_cached_key(|name| {
        let mut parts = name.splitn(2, '-');
        (number(parts.next()), number(parts.next()), name.clone())
    });
    let mut ahead = 0;
    for name in entries.iter().take_while(|name| *name != me) {
        // Its waiter may have left since the listing.
        let Some(entry) = queue.read(name)? else {
            continue;
        };
        let pid = name.split_once('-').map_or(name.as_str(), |(_, pid)| pid);
        if now() - entry.mtime <= 60 && matches!(kill0(pid), 0 | libc::EPERM) {
            ahead += 1;
        } else {
            queue.remove(name)?;
        }
    }
    Ok(ahead)
}

// Runs inside the signal handler too, hence libc calls on prebuilt strings and no allocation.
// Releases only a lock this process still holds: two waiters taking over one dead holder can
// race, and the loser must not delete the winner's lock on its way out. A queue or slot swapped
// for a link does not open, so nothing is deleted where it points.
fn cleanup() {
    let Some(paths) = PATHS.get() else { return };
    let root = paths.root.fd();
    let directory = libc::O_RDONLY | libc::O_DIRECTORY;
    unsafe {
        let queue = open_at(root, QUEUE_C, directory);
        if queue >= 0 {
            libc::unlinkat(queue, paths.entry.as_ptr(), 0);
            libc::close(queue);
        }
        let held = HOLDING.load(Ordering::SeqCst).checked_sub(1);
        let Some(slot) = held.and_then(|index| paths.slots.get(index)) else {
            return;
        };
        let dir = open_at(root, slot, directory);
        if dir < 0 {
            return;
        }
        let mut buf = [0u8; 32];
        let fd = open_at(dir, c"pid", libc::O_RDONLY);
        if fd >= 0 {
            let n = libc::read(fd, buf.as_mut_ptr().cast(), buf.len());
            libc::close(fd);
            let holder = &buf[..n.max(0) as usize];
            if holder.strip_suffix(b"\n").unwrap_or(holder) == paths.me.as_bytes() {
                libc::unlinkat(dir, c"pid".as_ptr(), 0);
                libc::unlinkat(dir, c"label".as_ptr(), 0);
                libc::unlinkat(root, slot.as_ptr(), libc::AT_REMOVEDIR);
            }
        }
        libc::close(dir);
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

/// Take `slot` when it is free, and say whether it did. The pid write is part of the acquire: it
/// fails when a waiter cleared the fresh lock as empty. The label goes in first, so a waiter that
/// reads the pid finds the label too.
fn take(root: &Dir, slot: &Slot, label: &str, me: &str) -> Result<bool, String> {
    let made = root.mkdir(&slot.name);
    // Refuses a link or a file at the slot's path, which would otherwise read as a holder.
    let Some(dir) = root.dir(&slot.name)? else {
        return Ok(false);
    };
    Ok(made.is_ok()
        && dir.create("label", &format!("{label}\n")).is_ok()
        && dir.create("pid", &format!("{me}\n")).is_ok())
}

/// Clear the lock a dead or killed holder left in `slot`, and say whether it did.
fn clear_stale(root: &Dir, slot: &Slot) -> Result<bool, String> {
    let Some(lock) = slot.inspect(root)? else {
        return Ok(false);
    };
    let holder = lock.holder();
    let notice = if holder.is_empty() {
        // No pid for over a minute: a holder killed between mkdir and its pid, or between the
        // release's unlink and rmdir.
        if lock.dir.mtime().is_none_or(|since| now() - since <= 60) {
            return Ok(false);
        }
        // An empty pid may be a holder stopped between creating it and writing it: removing it
        // would not stop that write, and the slot would have two holders.
        if lock.pid.is_some() {
            return Err(lock
                .dir
                .stray("pid", "empty, which a stopped holder may still write"));
        }
        "clearing an empty lock left by a killed holder".to_owned()
    } else {
        let since = lock.pid.as_ref().map_or_else(now, |pid| pid.mtime);
        // Re-read before clearing: the holder may have released and another run taken it.
        if alive(holder, since) || lock.dir.read("pid")?.is_none_or(|pid| pid.text != holder) {
            return Ok(false);
        }
        let label = lock.label.as_ref().map_or("", |label| &label.text);
        let (holder, label) = (shown(holder.as_bytes()), shown(label.as_bytes()));
        // Not in the empty case: a pid written after `inspect` stays, keeps the directory, and the
        // `rmdir` below then frees no slot someone holds.
        lock.dir.remove("pid")?;
        format!("taking over the stale lock of pid {holder} ({label})")
    };
    lock.dir.remove("label")?;
    match root.rmdir(&slot.name) {
        Ok(()) => {
            eprintln!("gate-lock: {notice}");
            Ok(true)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        // A file the lock did not make keeps the directory, so no retry can clear it. A pid or
        // label back in it is another run's, which took the slot meanwhile.
        Err(err) if matches!(err.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST)) => {
            let names = lock.dir.names();
            match names.iter().find(|name| *name != "pid" && *name != "label") {
                Some(name) => Err(lock.dir.stray(name, "not a file of gate-lock's")),
                None => Ok(false),
            }
        }
        Err(err) => Err(format!("{}: {err}", root.path(&slot.name))),
    }
}

/// The name to print for the holder `pid` of `slot`, or None once it has released: its label and
/// pid file went with it.
fn holder_name(root: &Dir, slot: &Slot, pid: &str) -> Result<Option<String>, String> {
    let lock = slot.inspect(root)?.filter(|lock| lock.holder() == pid);
    Ok(lock.map(|lock| {
        let label = lock.label.map(|label| label.text);
        shown(label.unwrap_or_else(|| format!("pid {pid}")).as_bytes())
    }))
}

/// Queue as `entry` until one of `slots` is taken, and return its number.
fn wait(root: &Dir, slots: &[Slot], entry: &str, label: &str, me: &str) -> Result<usize, String> {
    let mut last_notice = 0;
    'poll: loop {
        let queue = open_queue(root)?;
        queue.touch(entry)?;
        let ahead = count_ahead(&queue, entry)?;
        // Only the head takes a slot, so slots go in arrival order. Only the head clears a lock,
        // so no waiter behind it can clear the lock the head just took.
        if ahead == 0 {
            for (index, slot) in slots.iter().enumerate() {
                if take(root, slot, label, me)? {
                    // An entry left behind goes stale; the slot is held either way.
                    let _ = queue.remove(entry);
                    return Ok(index + 1);
                }
            }
            for slot in slots {
                if clear_stale(root, slot)? {
                    continue 'poll;
                }
            }
        }
        let now = now();
        // The notice names the longest-held slot: a hung holder ends up there.
        let mut oldest: Option<(i64, String, &Slot)> = None;
        for slot in slots {
            let pid = slot.inspect(root)?.and_then(|lock| lock.pid);
            let Some(pid) = pid.filter(|pid| !pid.text.is_empty()) else {
                continue;
            };
            if oldest.as_ref().is_none_or(|(since, ..)| pid.mtime < *since) {
                oldest = Some((pid.mtime, pid.text, slot));
            }
        }
        if let Some((since, holder, slot)) = oldest.filter(|_| now - last_notice >= 60) {
            // A holder that released since its pid was read: retry the acquire instead.
            let Some(name) = holder_name(root, slot, &holder)? else {
                continue;
            };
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
                let dir = root.path(&slot.name);
                let holder = shown(holder.as_bytes());
                eprintln!("gate-lock: pid {holder} (user {user}) holds the lock; if it runs no gate, rm -rf {dir}");
            }
            last_notice = now;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Leave the queue and stop on a path the lock cannot use.
fn refuse(reason: String) -> ! {
    cleanup();
    eprintln!("gate-lock: {reason}");
    exit(1)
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
    // Verify's sandbox closes that checkout, and `hold` passes a command through there.
    let count = if sandboxed() && !args.is_empty() {
        1
    } else {
        slots(&Config::load(main)).unwrap_or_else(|reason| {
            eprintln!("gate-lock: {reason}");
            exit(2)
        })
    };
    hold(&common_dir, count, label, args)
}

fn sandboxed() -> bool {
    std::env::var_os("VERIFY_SANDBOXED").is_some_and(|value| !value.is_empty())
}

/// Run `args` under one of the `count` slots of the gate lock of the repository `common_dir`,
/// and exit with its status.
pub fn hold(common_dir: &str, count: usize, label: String, args: &[String]) -> ! {
    // In verify's sandbox the lock is neither writable nor its holder visible, so no slot can be
    // taken there: the command runs under whatever slot verify took outside, if any.
    if !args.is_empty() && sandboxed() {
        let err = Command::new(&args[0]).args(&args[1..]).exec();
        eprintln!("gate-lock: exec: {}: {err}", args[0]);
        exit(1);
    }
    let c = |s: &str| CString::new(s).unwrap_or_default();
    // Every mkdir failure below reads as contention, so a lock that can never be made (git older
    // than 2.31 prints --path-format back, an unwritable .git) would wait forever.
    let writable = unsafe { libc::access(c(common_dir).as_ptr(), libc::W_OK) } == 0;
    let Some(root) = Dir::root(common_dir).ok().filter(|_| writable) else {
        eprintln!(
            "gate-lock: cannot create {common_dir}/{}",
            Slot::new(1).name
        );
        exit(1)
    };
    // A command run under the lock (verify inside a held lock, any nested gate-lock call) passes
    // straight through. A leaked GATE_LOCK_HELD only counts while its pid is alive and is the
    // holder of the slot GATE_SLOT names, so it cannot skip the queue. That slot may be past
    // `count`, which a caller can read from another project.env.
    let held = std::env::var("GATE_LOCK_HELD").unwrap_or_default();
    if !held.is_empty() && !args.is_empty() {
        let lock = Slot::new(held_slot())
            .inspect(&root)
            .unwrap_or_else(|reason| refuse(reason));
        let pid = lock.and_then(|lock| lock.pid);
        if pid.is_some_and(|pid| pid.text == held && alive(&held, pid.mtime)) {
            let err = Command::new(&args[0]).args(&args[1..]).exec();
            eprintln!("gate-lock: exec: {}: {err}", args[0]);
            exit(1);
        }
    }

    let me = std::process::id().to_string();
    // Seconds: arrivals within one second queue by pid.
    let entry = format!("{}-{me}", now());
    let slots: Vec<Slot> = (1..=count).map(Slot::new).collect();
    let paths = PATHS.get_or_init(|| Paths {
        root,
        entry: c(&entry),
        slots: slots.iter().map(|slot| c(&slot.name)).collect(),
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

    let number =
        wait(&paths.root, &slots, &entry, &label, &me).unwrap_or_else(|reason| refuse(reason));
    HOLDING.store(number, Ordering::SeqCst);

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

#[cfg(test)]
mod tests {
    use super::{holder_name, Dir, Slot};
    use std::fs;

    // The release can land between the scan that read the holder and its notice.
    #[test]
    fn names_no_holder_that_released_since_it_was_read() {
        let dir = std::env::temp_dir().join(format!("gate-lock-released-{}", std::process::id()));
        let lock = dir.join("gate-lock");
        fs::create_dir_all(&lock).expect("create the lock");
        fs::write(lock.join("label"), "first\n").expect("write the label");
        fs::write(lock.join("pid"), "7\n").expect("write the pid");
        let root = Dir::root(&dir.display().to_string()).expect("open the root");
        let name = |pid| holder_name(&root, &Slot::new(1), pid).expect("read the slot");
        assert_eq!(name("7").as_deref(), Some("first"));
        assert_eq!(name("8"), None);
        fs::remove_dir_all(&lock).expect("release the lock");
        assert_eq!(name("7"), None);
        fs::remove_dir_all(&dir).expect("remove the directory");
    }
}
