mod common;

use common::{git, hook, TempDir};
use std::fs::{self, File};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::Once;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

// The groups of the live children, for the handler that ends them when the runner is stopped.
static GROUPS: [AtomicI32; 1024] = [const { AtomicI32::new(0) }; 1024];
static NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);
static HANDLER: Once = Once::new();

// Each child leads its own process group, so a signal to the runner's group no longer ends it
// and its drop never runs when the runner dies of that signal. The runner ends the groups
// itself before it dies.
extern "C" fn end_children(sig: libc::c_int) {
    for group in &GROUPS {
        let pid = group.load(Ordering::Relaxed);
        if pid > 0 {
            // SAFETY: killpg is async-signal-safe.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
    }
    // SAFETY: signal and raise are async-signal-safe.
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

/// A background process in its own process group, killed on drop so a failed assertion leaves
/// none behind. The second field is its slot in `GROUPS`.
struct Bg(Child, usize);

impl Bg {
    fn pid(&self) -> String {
        self.0.id().to_string()
    }

    fn alive(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }

    /// The exit code, or minus the signal that ended it, so a failed assert names the signal.
    /// A SIGKILL fails at once, naming the pid (also its group) and the test process: only
    /// `drop` sends one here, and it never reaches `finish`. A call still running after 30 s
    /// counts as hung.
    fn finish(&mut self) -> i32 {
        let start = Instant::now();
        loop {
            if let Some(status) = self.0.try_wait().expect("wait for the process") {
                GROUPS[self.1].store(0, Ordering::Relaxed);
                assert_ne!(
                    status.signal(),
                    Some(libc::SIGKILL),
                    "pid {} (its own process group) died of SIGKILL, which this suite does not send; test process {}",
                    self.0.id(),
                    std::process::id()
                );
                return status
                    .code()
                    .unwrap_or_else(|| -status.signal().unwrap_or(0));
            }
            assert!(start.elapsed() < Duration::from_secs(30), "the call hung");
            sleep(Duration::from_millis(50));
        }
    }

    fn terminate(&mut self) {
        Command::new("kill")
            .arg(self.pid())
            .status()
            .expect("run kill");
        self.finish();
    }
}

impl Drop for Bg {
    fn drop(&mut self) {
        // A child still running takes its commands down with it; a reaped one is not signalled.
        if matches!(self.0.try_wait(), Ok(None)) {
            // SAFETY: killpg on the group this child leads, while it is unreaped.
            unsafe { libc::killpg(self.0.id() as i32, libc::SIGKILL) };
        }
        let _ = self.0.wait();
        GROUPS[self.1].store(0, Ordering::Relaxed);
    }
}

fn start(command: &mut Command, stderr: Stdio) -> Bg {
    // Before the first spawn, so every child inherits the same dispositions.
    HANDLER.call_once(|| {
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            // SAFETY: the handler only calls async-signal-safe functions.
            unsafe {
                let handler = end_children as extern "C" fn(libc::c_int) as libc::sighandler_t;
                // A signal the runner was told to ignore (SIGINT in a background job, SIGHUP
                // under nohup) stays ignored, as a shell trap leaves it.
                if libc::signal(sig, handler) == libc::SIG_IGN {
                    libc::signal(sig, libc::SIG_IGN);
                }
            }
        }
    });
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .process_group(0)
        .spawn()
        .expect("spawn the process");
    // Its own group leads with its own pid.
    let slot = NEXT_SLOT.fetch_add(1, Ordering::Relaxed) % GROUPS.len();
    GROUPS[slot].store(child.id() as i32, Ordering::Relaxed);
    Bg(child, slot)
}

fn sleeper() -> Bg {
    start(Command::new("sleep").arg("30"), Stdio::null())
}

fn dead_pid() -> String {
    let mut gone = start(&mut Command::new("true"), Stdio::null());
    gone.finish();
    gone.pid()
}

// Polls for 20 s: a waiter's git calls and 2 s polls take an unknown time on a loaded host.
fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if done() {
            return true;
        }
        sleep(Duration::from_millis(100));
    }
    false
}

fn backdate(path: &Path, secs: u64) {
    let then = SystemTime::now() - Duration::from_secs(secs);
    File::open(path)
        .and_then(|file| file.set_modified(then))
        .expect("backdate the path");
}

/// Date a fake queue entry or an empty-pid lock directory an hour ahead: the waiter counts anything touched within the
/// last minute as live, so a test that runs long must not see it go stale.
fn keep_fresh(path: &Path) {
    let then = SystemTime::now() + Duration::from_secs(3600);
    File::open(path)
        .and_then(|file| file.set_modified(then))
        .expect("date the path ahead");
}

fn age(path: &Path) -> Option<Duration> {
    fs::metadata(path).ok()?.modified().ok()?.elapsed().ok()
}

struct Repo(TempDir);

impl Repo {
    fn new(test: &str) -> Repo {
        let repo = Repo(TempDir::new(test));
        git(repo.0.path(), &["init", "-q", "-b", "feature/x", "w"]);
        git(&repo.dir(), &["commit", "-q", "--allow-empty", "-m", "a"]);
        repo
    }

    fn dir(&self) -> PathBuf {
        self.0.path().join("w")
    }

    fn lock(&self) -> PathBuf {
        self.dir().join(".git/gate-lock")
    }

    fn queue(&self) -> PathBuf {
        self.dir().join(".git/gate-lock.queue")
    }

    fn scratch(&self, name: &str) -> String {
        self.0.path().join(name).display().to_string()
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.scratch(name)).unwrap_or_default()
    }

    fn gl(&self, args: &[&str]) -> Command {
        let mut command = hook("gate-lock");
        command.current_dir(self.dir()).args(args);
        command
    }

    /// Start a gate-lock call whose stderr lands in the `err` scratch file.
    fn waiter(&self, command: &mut Command) -> Bg {
        let err = File::create(self.scratch("err")).expect("create the err file");
        start(command, err.into())
    }

    /// Start a call that queues under `label` and logs it once it holds the lock.
    fn wait_as(&self, label: &str) -> Bg {
        let script = format!("echo {label} >>'{}'", self.scratch("log"));
        start(
            self.gl(&["sh", "-c", &script])
                .env("GATE_LOCK_LABEL", label),
            Stdio::null(),
        )
    }

    /// Start a holder running `script` under `label` and wait until it holds the lock.
    fn holder(&self, label: &str, script: &str) -> Bg {
        let holder = start(
            self.gl(&["bash", "-c", script])
                .env("GATE_LOCK_LABEL", label),
            Stdio::null(),
        );
        let pid = self.lock().join("pid");
        assert!(wait_for(
            || fs::metadata(&pid).is_ok_and(|meta| meta.len() > 0)
        ));
        holder
    }

    fn second_lock(&self) -> PathBuf {
        self.dir().join(".git/gate-lock.2")
    }

    /// Like `holder`, for the call that takes the second slot.
    fn second_holder(&self, label: &str, script: &str) -> Bg {
        let holder = start(
            self.gl(&["bash", "-c", script])
                .env("GATE_LOCK_LABEL", label),
            Stdio::null(),
        );
        let pid = self.second_lock().join("pid");
        assert!(wait_for(
            || fs::metadata(&pid).is_ok_and(|meta| meta.len() > 0)
        ));
        holder
    }

    /// Set `GATE_SLOTS` in the project.env of the checkout `dir`.
    fn set_slots(&self, dir: &Path, value: &str) {
        let config = dir.join(".claude");
        fs::create_dir_all(&config).expect("create the config dir");
        fs::write(config.join("project.env"), format!("GATE_SLOTS={value}\n"))
            .expect("write project.env");
    }

    /// A script that ends once the `err` file shows `text`, or after 20 s against a hang.
    fn until_err(&self, text: &str) -> String {
        let err = self.scratch("err");
        format!("for _ in $(seq 200); do grep -qs '{text}' '{err}' && break; sleep 0.1; done")
    }

    fn until_go(&self) -> String {
        format!(
            "for _ in $(seq 200); do [ -e '{}' ] && break; sleep 0.1; done",
            self.scratch("go")
        )
    }

    fn go(&self) {
        fs::write(self.scratch("go"), "").expect("write the go file");
    }

    fn fake_lock(&self, pid: &str) {
        fs::create_dir(self.lock()).expect("create the lock");
        fs::write(self.lock().join("pid"), format!("{pid}\n")).expect("write the pid");
    }

    fn fake_entry(&self, name: &str) -> PathBuf {
        fs::create_dir_all(self.queue()).expect("create the queue");
        let entry = self.queue().join(name);
        fs::write(&entry, "").expect("write the queue entry");
        keep_fresh(&entry);
        entry
    }

    fn entries(&self) -> Vec<String> {
        fs::read_dir(self.queue())
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn polled(&self, waiter: &Bg) {
        let suffix = format!("-{}", waiter.pid());
        assert!(wait_for(|| self
            .entries()
            .iter()
            .any(|entry| entry.ends_with(&suffix))));
    }

    /// Return once `waiter` has gone through two whole polls and is still queued. A poll touches
    /// its entry before it decides, so the entry going fresh twice means the first decision is
    /// done, whatever the load: no fixed sleep has to be long enough.
    fn polled_twice(&self, waiter: &Bg) {
        self.polled(waiter);
        let suffix = format!("-{}", waiter.pid());
        let entry = || {
            let name = self
                .entries()
                .into_iter()
                .find(|name| name.ends_with(&suffix));
            name.map(|name| self.queue().join(name))
        };
        for _ in 0..2 {
            let path = entry().expect("the waiter's entry");
            backdate(&path, 3600);
            assert!(
                wait_for(|| {
                    entry().is_some_and(|path| {
                        age(&path).is_some_and(|age| age < Duration::from_secs(60))
                    })
                }),
                "no further poll: {}",
                self.read("err")
            );
        }
    }

    /// A directory outside `.git` holding an hour-old file of each name, as a planted link
    /// would point at.
    fn outside(&self, files: &[&str]) -> PathBuf {
        let outside = self.0.path().join("outside");
        fs::create_dir_all(&outside).expect("create the outside dir");
        for name in files {
            let file = outside.join(name);
            fs::write(&file, "999999999\n").expect("write the outside file");
            backdate(&file, 3600);
        }
        outside
    }

    /// Run a call that must stop on `path`, before its command, and return what it printed.
    fn refused(&self, path: &Path) -> String {
        let ran = self.scratch("ran");
        let mut call = self.waiter(&mut self.gl(&["touch", &ran]));
        assert_eq!(call.finish(), 1, "{}", self.read("err"));
        assert!(!Path::new(&ran).exists());
        let err = self.read("err");
        // git resolves the fixture's symlinked tmp path, so match the path's tail.
        let tail = path.strip_prefix(self.0.path()).expect("a fixture path");
        let named = format!("/{} ", tail.display());
        assert!(
            err.starts_with("gate-lock: /") && err.contains(&named),
            "{named}: {err}"
        );
        err
    }

    fn holder_pid(&self) -> String {
        fs::read_to_string(self.lock().join("pid"))
            .unwrap_or_default()
            .trim()
            .to_owned()
    }
}

#[test]
fn serialises_two_holders_and_names_the_holder_to_the_waiter() {
    let repo = Repo::new("serialise");
    let log = repo.scratch("log");
    let first = format!(
        "echo s1 >>'{log}'; {}; echo e1 >>'{log}'",
        repo.until_err("gate-lock: waiting")
    );
    let mut holder = repo.holder("first", &first);
    let second = format!("echo s2 >>'{log}'; echo e2 >>'{log}'");
    assert_eq!(
        repo.waiter(&mut repo.gl(&["bash", "-c", &second])).finish(),
        0
    );
    holder.finish();
    assert_eq!(repo.read("log"), "s1\ne1\ns2\ne2\n");
    let err = repo.read("err");
    assert!(
        err.contains("gate-lock: waiting for first (held 0m"),
        "{err}"
    );
    assert!(err.contains("queue position 1)"), "{err}");
    assert!(!err.contains("rm -rf"), "{err}");
}

// The holder lets go just after A's poll, and B and C poll at other points of the 2 s cycle, so
// they poll first: only the queue keeps the arrival order. Each starts over 1 s after the last
// one's first poll, so in a later second.
#[test]
fn gives_the_lock_in_arrival_order() {
    let repo = Repo::new("order");
    let (mark, a_pid) = (repo.scratch("mark"), repo.scratch("a"));
    let script = format!(
        "{}; touch '{mark}'; for _ in $(seq 200); do \
         [ -n \"$(find '{}' -name \"*-$(cat '{a_pid}')\" -newer '{mark}')\" ] && break; \
         sleep 0.05; done",
        repo.until_go(),
        repo.queue().display()
    );
    let mut holder = repo.holder("holder", &script);
    let mut waiters = Vec::new();
    for label in ["A", "B", "C"] {
        let waiter = repo.wait_as(label);
        if label == "A" {
            fs::write(&a_pid, waiter.pid()).expect("write A's pid");
        }
        repo.polled(&waiter);
        sleep(Duration::from_millis(1100));
        waiters.push(waiter);
    }
    repo.go();
    holder.finish();
    for waiter in &mut waiters {
        assert_eq!(waiter.finish(), 0);
    }
    assert_eq!(repo.read("log"), "A\nB\nC\n");
}

#[test]
fn skips_a_waiter_killed_while_queued_and_drops_its_entry() {
    let repo = Repo::new("killed-waiter");
    let mut holder = repo.holder("holder", &repo.until_go());
    let a = repo.wait_as("A");
    repo.polled(&a);
    sleep(Duration::from_millis(1100));
    let mut b = repo.wait_as("B");
    repo.polled(&b);
    drop(a);
    repo.go();
    holder.finish();
    assert_eq!(b.finish(), 0);
    assert_eq!(repo.read("log"), "B\n");
    assert!(repo.entries().is_empty(), "{:?}", repo.entries());
}

// pid 1 is alive and not this user's: kill fails with EPERM, as on a process in another sandbox.
#[test]
fn keeps_the_place_of_a_fresh_entry_whose_pid_it_may_not_signal() {
    let repo = Repo::new("eperm-entry");
    repo.fake_entry("1000000000-1");
    let mut waiter = repo.waiter(&mut repo.gl(&["true"]));
    repo.polled_twice(&waiter);
    assert!(waiter.alive(), "{}", repo.read("err"));
}

#[test]
fn drops_an_entry_not_touched_for_a_minute() {
    let repo = Repo::new("stale-entry");
    backdate(&repo.fake_entry("1000000000-1"), 3600);
    assert_eq!(repo.waiter(&mut repo.gl(&["true"])).finish(), 0);
}

#[test]
fn touches_its_entry_on_every_poll_and_drops_it_when_terminated() {
    let repo = Repo::new("touch-entry");
    let old = sleeper();
    repo.fake_lock(&old.pid());
    let mut waiter = repo.waiter(&mut repo.gl(&["true"]));
    repo.polled(&waiter);
    let entry = repo.queue().join(&repo.entries()[0]);
    backdate(&entry, 3600);
    assert!(wait_for(
        || age(&entry).is_some_and(|age| age < Duration::from_secs(60))
    ));
    waiter.terminate();
    assert!(repo.entries().is_empty(), "{:?}", repo.entries());
}

#[test]
fn queues_a_later_arrival_with_a_lower_pid_behind() {
    let repo = Repo::new("later-arrival");
    repo.fake_entry("9999999999-1");
    assert_eq!(repo.waiter(&mut repo.gl(&["true"])).finish(), 0);
}

// A 9-digit epoch is older than a 10-digit one: the order is numeric, not by name.
#[test]
fn orders_the_queue_by_number() {
    let repo = Repo::new("numeric-order");
    let old = sleeper();
    repo.fake_lock(&old.pid());
    repo.fake_entry("999999999-1");
    let mut waiter = repo.waiter(&mut repo.gl(&["true"]));
    assert!(
        wait_for(|| repo.read("err").contains("queue position 2)")),
        "{}",
        repo.read("err")
    );
    assert!(waiter.alive());
}

#[test]
fn leaves_a_dead_holder_lock_to_the_head_of_the_queue() {
    let repo = Repo::new("behind-head");
    let dead = dead_pid();
    repo.fake_lock(&dead);
    repo.fake_entry("999999999-1");
    let waiter = repo.waiter(&mut repo.gl(&["true"]));
    repo.polled_twice(&waiter);
    assert_eq!(repo.holder_pid(), dead);
}

#[test]
fn exits_with_the_command_status_and_releases_the_lock() {
    let repo = Repo::new("status");
    assert_eq!(repo.waiter(&mut repo.gl(&["false"])).finish(), 1);
    assert!(!repo.lock().exists());
    assert_eq!(
        repo.waiter(&mut repo.gl(&["sh", "-c", "exit 7"])).finish(),
        7
    );
    assert_eq!(
        repo.waiter(&mut repo.gl(&["no-such-command-here"]))
            .finish(),
        127
    );
    assert!(!repo.lock().exists());
}

fn interrupt(pid: &str) {
    let sent = Command::new("kill").args(["-INT", pid]).status();
    assert!(sent.expect("run kill").success());
}

#[test]
fn holds_the_lock_through_an_interrupt_until_the_command_ends() {
    let repo = Repo::new("interrupt");
    let mut holder = repo.holder("held", &format!("{}; exit 7", repo.until_go()));
    interrupt(&holder.pid());
    sleep(Duration::from_millis(500));
    assert_eq!(repo.holder_pid(), holder.pid());
    repo.go();
    assert_eq!(holder.finish(), 7);
    assert!(!repo.lock().exists());
}

#[test]
fn dies_of_the_interrupt_that_killed_its_command() {
    let repo = Repo::new("interrupt-both");
    let mut command = repo.gl(&["bash", "-c", "kill -INT $PPID; kill -INT $$"]);
    // A runner started as a background job ignores SIGINT, and the call would inherit that.
    // SAFETY: signal is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
    let mut call = repo.waiter(&mut command);
    call.finish();
    let status = call.0.wait().expect("read the status");
    assert_eq!(status.signal(), Some(libc::SIGINT));
    assert!(!repo.lock().exists());
}

// No case can hold the gap between the acquire's two writes open, so this pins their order.
#[test]
fn writes_the_label_before_the_pid() {
    let src = include_str!("../src/gate_lock.rs");
    let label = src.find(r#"dir.create("label""#).expect("label write");
    let pid = src.find(r#"dir.create("pid""#).expect("pid write");
    assert!(label < pid);
}

#[test]
fn takes_over_a_dead_pid_lock() {
    let repo = Repo::new("dead-pid");
    repo.fake_lock(&dead_pid());
    assert_eq!(repo.waiter(&mut repo.gl(&["true"])).finish(), 0);
    assert!(
        repo.read("err")
            .contains("taking over the stale lock of pid"),
        "{}",
        repo.read("err")
    );
    assert!(!repo.lock().exists());
}

#[test]
fn clears_an_empty_lock_older_than_a_minute() {
    let repo = Repo::new("empty-lock");
    fs::create_dir(repo.lock()).expect("create the lock");
    backdate(&repo.lock(), 3600);
    assert_eq!(repo.waiter(&mut repo.gl(&["true"])).finish(), 0);
    let err = repo.read("err");
    assert!(err.contains("clearing an empty lock"), "{err}");
}

// A holder killed between its label write and its pid write.
#[test]
fn clears_an_old_lock_holding_only_a_label() {
    let repo = Repo::new("label-only");
    fs::create_dir(repo.lock()).expect("create the lock");
    fs::write(repo.lock().join("label"), "first\n").expect("write the label");
    backdate(&repo.lock(), 3600);
    assert_eq!(repo.waiter(&mut repo.gl(&["true"])).finish(), 0);
}

// Two waiters racing on one dead holder can both take its lock: the loser's exit must leave the
// winner's lock alone.
#[test]
fn keeps_a_lock_taken_over_from_the_exiting_holder() {
    let repo = Repo::new("taken-over");
    let mut holder = repo.holder("holder", &repo.until_go());
    let taker = sleeper();
    fs::write(repo.lock().join("pid"), format!("{}\n", taker.pid())).expect("write the pid");
    repo.go();
    holder.finish();
    assert_eq!(repo.holder_pid(), taker.pid());
}

#[test]
fn runs_a_nested_call_at_once() {
    let repo = Repo::new("nested");
    let nested = [env!("CARGO_BIN_EXE_claude-hooks"), "gate-lock", "true"];
    assert_eq!(repo.waiter(&mut repo.gl(&nested)).finish(), 0);
}

#[test]
fn runs_a_nested_call_whose_holder_it_may_not_signal_and_leaves_the_lock() {
    let repo = Repo::new("nested-eperm");
    repo.fake_lock("1");
    assert_eq!(
        repo.waiter(repo.gl(&["true"]).env("GATE_LOCK_HELD", "1"))
            .finish(),
        0
    );
    assert_eq!(repo.holder_pid(), "1");
}

#[test]
fn queues_a_nested_call_whose_unsignalable_holder_is_past_two_hours() {
    let repo = Repo::new("nested-stale");
    repo.fake_lock("1");
    backdate(&repo.lock().join("pid"), 3 * 3600);
    assert_eq!(
        repo.waiter(repo.gl(&["true"]).env("GATE_LOCK_HELD", "1"))
            .finish(),
        0
    );
    let err = repo.read("err");
    assert!(err.contains("taking over the stale lock of pid 1"), "{err}");
}

#[test]
fn queues_under_a_gate_lock_held_that_names_another_process() {
    let repo = Repo::new("stale-held");
    let mut holder = repo.holder("holder", &repo.until_err("gate-lock: waiting"));
    let me = std::process::id().to_string();
    assert_eq!(
        repo.waiter(repo.gl(&["true"]).env("GATE_LOCK_HELD", me))
            .finish(),
        0
    );
    holder.finish();
    assert!(
        repo.read("err").contains("waiting for holder"),
        "{}",
        repo.read("err")
    );
}

#[test]
fn keeps_waiting_for_a_live_holder_it_may_not_signal() {
    let repo = Repo::new("eperm-holder");
    repo.fake_lock("1");
    let mut waiter = repo.waiter(&mut repo.gl(&["true"]));
    repo.polled_twice(&waiter);
    assert!(waiter.alive(), "{}", repo.read("err"));
    assert_eq!(repo.holder_pid(), "1");
}

// The same holder past 2 h: a pid reused by another user's process.
#[test]
fn takes_over_an_unsignalable_holder_past_two_hours() {
    let repo = Repo::new("eperm-stale");
    repo.fake_lock("1");
    backdate(&repo.lock().join("pid"), 3 * 3600);
    assert_eq!(repo.waiter(&mut repo.gl(&["true"])).finish(), 0);
}

#[test]
fn names_the_pid_and_user_of_a_long_held_lock() {
    let repo = Repo::new("long-held");
    let script = repo.until_err("holds the lock");
    let mut old = start(Command::new("bash").args(["-c", &script]), Stdio::null());
    repo.fake_lock(&old.pid());
    backdate(&repo.lock().join("pid"), 3 * 3600);
    let mut waiter = repo.waiter(&mut repo.gl(&["true"]));
    // Reaped here: an exited child not yet waited for still answers a signal.
    old.finish();
    assert_eq!(waiter.finish(), 0);
    let err = repo.read("err");
    let advice = err
        .lines()
        .find(|line| line.contains("holds the lock"))
        .unwrap_or_default();
    assert!(
        advice.starts_with(&format!("gate-lock: pid {} (user ", old.pid())),
        "{err}"
    );
    // git resolves the fixture's symlinked tmp path, so match the lock path's tail.
    assert!(
        advice.contains("rm -rf /") && advice.ends_with("/w/.git/gate-lock"),
        "{err}"
    );
}

// A lock with no pid yet, as a holder's between its mkdir and its writes: a notice would name no
// holder.
#[test]
fn prints_no_notice_for_a_lock_with_no_pid_yet() {
    let repo = Repo::new("no-pid");
    fs::create_dir(repo.lock()).expect("create the lock");
    let ran = repo.scratch("ran");
    let mut waiter = repo.waiter(&mut repo.gl(&["touch", &ran]));
    repo.polled_twice(&waiter);
    fs::remove_dir(repo.lock()).expect("remove the lock");
    assert_eq!(waiter.finish(), 0);
    assert!(
        !repo.read("err").contains("waiting for"),
        "{}",
        repo.read("err")
    );
    assert!(Path::new(&ran).exists());
}

#[test]
fn takes_a_worktree_lock_in_the_git_common_dir() {
    let repo = Repo::new("worktree");
    git(
        &repo.dir(),
        &["worktree", "add", "-q", "../w2", "-b", "feature/w2"],
    );
    let lock = repo.lock().display().to_string();
    let mut command = hook("gate-lock");
    command
        .current_dir(repo.0.path().join("w2"))
        .args(["test", "-d", &lock]);
    assert_eq!(repo.waiter(&mut command).finish(), 0);
}

#[test]
fn runs_as_many_commands_at_once_as_gate_slots() {
    let repo = Repo::new("two-slots");
    repo.set_slots(&repo.dir(), "2");
    let mut first = repo.holder("first", &repo.until_go());
    // The notice names the longest-held slot, and lock ages count whole seconds.
    backdate(&repo.lock().join("pid"), 5);
    let mut second = repo.second_holder("second", &repo.until_go());
    let mut third = repo.waiter(&mut repo.gl(&["true"]));
    assert!(
        wait_for(|| repo
            .read("err")
            .contains("gate-lock: waiting for first (held 0m")),
        "{}",
        repo.read("err")
    );
    assert!(repo.read("err").contains("queue position 1)"));
    assert!(first.alive() && second.alive() && third.alive());
    repo.go();
    for call in [&mut first, &mut second, &mut third] {
        assert_eq!(call.finish(), 0);
    }
    assert!(!repo.lock().exists() && !repo.second_lock().exists());
}

#[test]
fn names_the_longest_held_slot_to_the_waiter() {
    let repo = Repo::new("oldest-slot");
    repo.set_slots(&repo.dir(), "2");
    let mut first = repo.holder("first", &repo.until_go());
    let mut second = repo.second_holder("second", &repo.until_go());
    backdate(&repo.second_lock().join("pid"), 3 * 3600);
    let mut third = repo.waiter(&mut repo.gl(&["true"]));
    assert!(
        wait_for(|| {
            let err = repo.read("err");
            err.contains("waiting for second (held 180m")
                && err
                    .lines()
                    .any(|line| line.contains("rm -rf") && line.ends_with("/.git/gate-lock.2"))
        }),
        "{}",
        repo.read("err")
    );
    repo.go();
    for call in [&mut first, &mut second, &mut third] {
        assert_eq!(call.finish(), 0);
    }
}

#[test]
fn takes_over_a_dead_holder_of_the_second_slot_alone() {
    let repo = Repo::new("second-dead");
    repo.set_slots(&repo.dir(), "2");
    let live = sleeper();
    repo.fake_lock(&live.pid());
    fs::create_dir(repo.second_lock()).expect("create the lock");
    let pid = repo.second_lock().join("pid");
    fs::write(pid, format!("{}\n", dead_pid())).expect("write the pid");
    assert_eq!(repo.waiter(&mut repo.gl(&["true"])).finish(), 0);
    assert_eq!(repo.holder_pid(), live.pid());
    assert!(!repo.second_lock().exists());
}

#[test]
fn releases_the_second_slot_alone_when_terminated() {
    let repo = Repo::new("second-terminated");
    repo.set_slots(&repo.dir(), "2");
    let mut first = repo.holder("first", &repo.until_go());
    let mut second = repo.second_holder("second", &repo.until_go());
    second.terminate();
    assert!(!repo.second_lock().exists());
    assert_eq!(repo.holder_pid(), first.pid());
    repo.go();
    assert_eq!(first.finish(), 0);
}

// The nested call counts one slot, as one in a checkout with another project.env would.
#[test]
fn runs_a_nested_call_of_the_second_slot_at_once() {
    let repo = Repo::new("second-nested");
    repo.set_slots(&repo.dir(), "2");
    let mut first = repo.holder("first", &repo.until_go());
    let nested = format!(
        "echo GATE_SLOTS=1 >.claude/project.env; '{}' gate-lock true",
        env!("CARGO_BIN_EXE_claude-hooks")
    );
    let mut second = repo.waiter(&mut repo.gl(&["bash", "-c", &nested]));
    assert_eq!(second.finish(), 0, "{}", repo.read("err"));
    assert!(first.alive());
    repo.go();
    assert_eq!(first.finish(), 0);
}

#[test]
fn counts_the_slots_of_the_main_checkout_from_a_worktree() {
    let repo = Repo::new("main-slots");
    git(
        &repo.dir(),
        &["worktree", "add", "-q", "../w2", "-b", "feature/w2"],
    );
    let tree = repo.0.path().join("w2");
    repo.set_slots(&tree, "2");
    let mut holder = repo.holder("holder", &repo.until_go());
    let mut command = hook("gate-lock");
    command.current_dir(&tree).arg("true");
    let mut waiter = repo.waiter(&mut command);
    assert!(
        wait_for(|| repo.read("err").contains("waiting for holder")),
        "{}",
        repo.read("err")
    );
    assert!(!repo.second_lock().exists());
    repo.go();
    assert_eq!(holder.finish(), 0);
    assert_eq!(waiter.finish(), 0);
}

#[test]
fn refuses_a_gate_slots_that_counts_no_slot() {
    let repo = Repo::new("bad-slots");
    let ran = repo.scratch("ran");
    for value in ["0", "two", "-1", "65"] {
        repo.set_slots(&repo.dir(), value);
        assert_eq!(repo.waiter(&mut repo.gl(&["touch", &ran])).finish(), 2);
        let err = repo.read("err");
        assert!(err.contains("gate-lock: GATE_SLOTS must be"), "{err}");
    }
    assert!(!Path::new(&ran).exists());
    // Empty, and the highest count.
    for value in ["\"\"", "64"] {
        repo.set_slots(&repo.dir(), value);
        let code = repo.waiter(&mut repo.gl(&["touch", &ran])).finish();
        assert_eq!(code, 0, "{value}: {}", repo.read("err"));
    }
}

fn untouched(outside: &Path, files: &[&str]) {
    for name in files {
        let file = outside.join(name);
        let text = fs::read_to_string(&file).expect("the file stays");
        assert_eq!(text, "999999999\n", "{name}");
        assert!(age(&file).is_some_and(|age| age > Duration::from_secs(60)));
    }
}

fn mkfifo(path: &Path) {
    let made = Command::new("mkfifo").arg(path).status();
    assert!(made.is_ok_and(|status| status.success()));
}

#[test]
fn refuses_a_linked_queue_and_deletes_nothing_where_it_points() {
    let repo = Repo::new("linked-queue");
    let outside = repo.outside(&["1-999999999"]);
    symlink(&outside, repo.queue()).expect("plant the link");
    repo.refused(&repo.queue());
    untouched(&outside, &["1-999999999"]);
}

#[test]
fn refuses_a_file_at_the_queue_path() {
    let repo = Repo::new("file-queue");
    fs::write(repo.queue(), "keep\n").expect("plant the file");
    repo.refused(&repo.queue());
    assert_eq!(fs::read_to_string(repo.queue()).expect("read it"), "keep\n");
}

#[test]
fn refuses_a_queue_entry_that_is_not_a_plain_file() {
    let repo = Repo::new("entry-types");
    let outside = repo.outside(&["target"]);
    fs::create_dir_all(repo.queue()).expect("create the queue");
    let entry = repo.queue().join("1-999999999");
    symlink(outside.join("target"), &entry).expect("plant the link");
    repo.refused(&entry);
    untouched(&outside, &["target"]);
    assert_eq!(repo.entries(), ["1-999999999"]);
    fs::remove_file(&entry).expect("remove the link");
    fs::create_dir(&entry).expect("plant the dir");
    repo.refused(&entry);
    fs::remove_dir(&entry).expect("remove the dir");
    mkfifo(&entry);
    repo.refused(&entry);
}

// A worker picks the entry's name, and the lead reads the refusal.
#[test]
fn escapes_a_planted_name_in_its_refusal() {
    let repo = Repo::new("forged-name");
    fs::create_dir_all(repo.queue().join("1\ngate-lock: forged")).expect("plant the dir");
    assert_eq!(repo.waiter(&mut repo.gl(&["true"])).finish(), 1);
    let err = repo.read("err");
    assert!(err.contains(r"/1\u000agate-lock: forged is "), "{err}");
    assert_eq!(err.lines().count(), 1, "{err}");
}

// The waiter's own entry, swapped while it polls: touching it must not reach the target.
#[test]
fn refuses_its_own_entry_swapped_for_a_link() {
    let repo = Repo::new("own-entry");
    let outside = repo.outside(&["target"]);
    let old = sleeper();
    repo.fake_lock(&old.pid());
    let mut waiter = repo.waiter(&mut repo.gl(&["true"]));
    repo.polled(&waiter);
    let entry = repo.queue().join(&repo.entries()[0]);
    let link = repo.0.path().join("link");
    symlink(outside.join("target"), &link).expect("make the link");
    fs::rename(&link, &entry).expect("swap the entry");
    assert_eq!(waiter.finish(), 1, "{}", repo.read("err"));
    assert!(repo.read("err").contains("not a plain file"));
    untouched(&outside, &["target"]);
}

#[test]
fn refuses_a_linked_slot_and_deletes_nothing_where_it_points() {
    for slot in ["gate-lock", "gate-lock.2"] {
        let repo = Repo::new(&format!("linked-{slot}"));
        repo.set_slots(&repo.dir(), "2");
        // The first slot is held, so the call reaches the second.
        let live = sleeper();
        if slot == "gate-lock.2" {
            repo.fake_lock(&live.pid());
        }
        let outside = repo.outside(&["pid", "label"]);
        let path = repo.dir().join(".git").join(slot);
        symlink(&outside, &path).expect("plant the link");
        repo.refused(&path);
        untouched(&outside, &["pid", "label"]);
        assert!(repo.entries().is_empty(), "{:?}", repo.entries());
    }
}

#[test]
fn refuses_a_file_at_a_slot_path_instead_of_spinning() {
    for slot in ["gate-lock", "gate-lock.2"] {
        let repo = Repo::new(&format!("file-{slot}"));
        repo.set_slots(&repo.dir(), "2");
        let live = sleeper();
        if slot == "gate-lock.2" {
            repo.fake_lock(&live.pid());
        }
        let path = repo.dir().join(".git").join(slot);
        fs::write(&path, "").expect("plant the file");
        backdate(&path, 3600);
        repo.refused(&path);
        assert!(path.is_file());
    }
}

// A waiter behind the head neither takes nor clears a slot, and still stops on a planted one.
#[test]
fn refuses_a_file_at_a_slot_path_from_behind_the_head() {
    let repo = Repo::new("behind-file");
    repo.fake_entry("999999999-1");
    fs::write(repo.lock(), "").expect("plant the file");
    repo.refused(&repo.lock());
}

// The waiter's own entry, swapped for a directory while it polls.
#[test]
fn refuses_its_own_entry_swapped_for_a_directory() {
    let repo = Repo::new("own-entry-dir");
    let old = sleeper();
    repo.fake_lock(&old.pid());
    let mut waiter = repo.waiter(&mut repo.gl(&["true"]));
    repo.polled(&waiter);
    let entry = repo.queue().join(&repo.entries()[0]);
    // A rename cannot put a directory over a file, and a poll between the two calls makes the
    // file again, so retry until the directory is made; the deadline stops a swap that keeps
    // failing.
    let deadline = Instant::now() + Duration::from_secs(10);
    while fs::create_dir(&entry).is_err() {
        assert!(
            Instant::now() < deadline,
            "could not swap {} for a directory",
            entry.display()
        );
        let _ = fs::remove_file(&entry);
    }
    assert_eq!(waiter.finish(), 1, "{}", repo.read("err"));
    assert!(repo.read("err").contains("not a plain file"));
}

// The notice that a lock is cleared comes after the clearing, not before a refusal.
#[test]
fn prints_no_clearing_notice_when_a_foreign_file_stops_it() {
    for (name, notice, empty) in [
        ("notice-foreign", "taking over", false),
        ("notice-foreign-empty", "clearing an empty lock", true),
    ] {
        let repo = Repo::new(name);
        if empty {
            fs::create_dir(repo.lock()).expect("create the lock");
        } else {
            repo.fake_lock(&dead_pid());
        }
        fs::write(repo.lock().join("other"), "").expect("plant the file");
        if empty {
            // After the file: planting it renews the folder's age.
            backdate(&repo.lock(), 3600);
        }
        let ran = repo.scratch("ran");
        assert_eq!(repo.waiter(&mut repo.gl(&["touch", &ran])).finish(), 1);
        let err = repo.read("err");
        assert!(err.contains("is not a file of gate-lock's"), "{err}");
        assert!(!err.contains(notice), "{err}");
    }
}

#[test]
fn refuses_a_linked_pid_or_label() {
    for name in ["pid", "label"] {
        let repo = Repo::new(&format!("linked-{name}"));
        let outside = repo.outside(&["target"]);
        repo.fake_lock(&dead_pid());
        let path = repo.lock().join(name);
        let _ = fs::remove_file(&path);
        symlink(outside.join("target"), &path).expect("plant the link");
        repo.refused(&path);
        untouched(&outside, &["target"]);
        assert!(path.is_symlink());
    }
}

#[test]
fn refuses_a_pid_or_label_that_is_a_directory_or_a_fifo() {
    for name in ["pid", "label"] {
        let repo = Repo::new(&format!("typed-{name}"));
        fs::create_dir(repo.lock()).expect("create the lock");
        backdate(&repo.lock(), 3600);
        let path = repo.lock().join(name);
        fs::create_dir(&path).expect("plant the dir");
        repo.refused(&path);
        fs::remove_dir(&path).expect("remove the dir");
        mkfifo(&path);
        repo.refused(&path);
    }
}

#[test]
fn stops_on_a_foreign_file_in_a_stale_slot() {
    let repo = Repo::new("foreign-file");
    repo.fake_lock(&dead_pid());
    let path = repo.lock().join("other");
    fs::write(&path, "").expect("plant the file");
    let ran = repo.scratch("ran");
    assert_eq!(repo.waiter(&mut repo.gl(&["touch", &ran])).finish(), 1);
    let err = repo.read("err");
    assert!(
        err.contains("/.git/gate-lock/other is not a file of gate-lock's"),
        "{err}"
    );
    // The directory to remove: a path through it can be swapped for a link before then.
    assert!(err.contains("remove all of /"), "{err}");
    assert!(err.ends_with("/.git/gate-lock\n"), "{err}");
    assert!(path.exists() && !Path::new(&ran).exists());
}

// A holder stopped between making its pid file and writing it would write into a removed file and
// run beside the next holder, so the file is left for someone to remove.
#[test]
fn stops_on_an_empty_pid_instead_of_clearing_it() {
    let repo = Repo::new("empty-pid");
    fs::create_dir(repo.lock()).expect("create the lock");
    fs::write(repo.lock().join("pid"), "").expect("write the pid");
    backdate(&repo.lock(), 3600);
    let code = repo.waiter(&mut repo.gl(&["true"])).finish();
    let err = repo.read("err");
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("/.git/gate-lock/pid is empty"), "{err}");
    assert!(err.contains("remove all of /"), "{err}");
    assert!(err.ends_with("/.git/gate-lock\n"), "{err}");
    assert!(repo.lock().join("pid").exists());
}

// A holder that has made its pid file and not yet written it is healthy: only a minute of that
// is refused.
#[test]
fn waits_on_a_fresh_empty_pid() {
    let repo = Repo::new("fresh-empty-pid");
    fs::create_dir(repo.lock()).expect("create the lock");
    fs::write(repo.lock().join("pid"), "").expect("write the pid");
    keep_fresh(&repo.lock());
    let mut waiter = repo.waiter(&mut repo.gl(&["true"]));
    // Past a whole poll, which is when a refusal would come.
    repo.polled_twice(&waiter);
    assert!(waiter.alive(), "{}", repo.read("err"));
    assert!(repo.lock().join("pid").exists());
}

// A worker writes the label, so the escape bytes in it must not reach the lead's terminal.
#[test]
fn prints_a_holders_label_escaped() {
    let repo = Repo::new("label-escape");
    let old = sleeper();
    repo.fake_lock(&old.pid());
    fs::write(repo.lock().join("label"), "a\x1b[31mb\n").expect("write the label");
    let _waiter = repo.waiter(&mut repo.gl(&["true"]));
    assert!(wait_for(|| repo.read("err").contains("waiting for")));
    let err = repo.read("err");
    assert!(err.contains(r"waiting for a\u001b[31mb "), "{err:?}");
    assert!(!err.contains('\x1b'), "{err:?}");
}

// The same bytes in the label of a dead holder, which the takeover notice prints.
#[test]
fn prints_a_taken_over_holders_label_escaped() {
    let repo = Repo::new("takeover-escape");
    repo.fake_lock(&dead_pid());
    fs::write(repo.lock().join("label"), "a\x1b[31mb\n").expect("write the label");
    let code = repo.waiter(&mut repo.gl(&["true"])).finish();
    let err = repo.read("err");
    assert_eq!(code, 0, "{err:?}");
    assert!(err.contains(r"(a\u001b[31mb)"), "{err:?}");
    assert!(!err.contains('\x1b'), "{err:?}");
}

#[test]
fn stops_on_a_stale_slot_it_may_not_empty() {
    let repo = Repo::new("sealed-slot");
    repo.fake_lock(&dead_pid());
    let mode = |m| fs::set_permissions(repo.lock(), fs::Permissions::from_mode(m));
    mode(0o500).expect("seal the slot");
    let code = repo.waiter(&mut repo.gl(&["true"])).finish();
    mode(0o700).expect("unseal the slot");
    assert_eq!(code, 1, "{}", repo.read("err"));
    assert!(repo.read("err").contains("/.git/gate-lock/pid: "));
}

#[test]
fn refuses_a_queue_swapped_for_a_link_and_releases_nothing_through_it() {
    let repo = Repo::new("swapped-queue");
    let outside = repo.outside(&[]);
    let old = sleeper();
    repo.fake_lock(&old.pid());
    let mut waiter = repo.waiter(&mut repo.gl(&["true"]));
    repo.polled(&waiter);
    // Named like the waiter's own entry, which its way out removes.
    let own = outside.join(&repo.entries()[0]);
    fs::write(&own, "").expect("write the outside entry");
    // A poll between the two calls makes the queue again, so move that one too.
    assert!((0..20).any(|n| {
        let aside = repo.0.path().join(format!("aside-{n}"));
        fs::rename(repo.queue(), aside).is_ok() && symlink(&outside, repo.queue()).is_ok()
    }));
    assert_eq!(waiter.finish(), 1, "{}", repo.read("err"));
    assert!(own.exists());
}

// A live pid in the linked slot: following the link would run the command as nested.
#[test]
fn refuses_a_nested_call_through_a_linked_slot() {
    let repo = Repo::new("nested-linked");
    let outside = repo.outside(&[]);
    let live = sleeper();
    fs::write(outside.join("pid"), format!("{}\n", live.pid())).expect("write the pid");
    symlink(&outside, repo.lock()).expect("plant the link");
    let ran = repo.scratch("ran");
    let mut command = repo.gl(&["touch", &ran]);
    command.env("GATE_LOCK_HELD", live.pid());
    assert_eq!(repo.waiter(&mut command).finish(), 1);
    assert!(repo.read("err").contains("not a directory"));
    assert!(!Path::new(&ran).exists());
}

// The release, at the command's end and in the signal handler, with the slot swapped for a link
// to a directory whose pid file names this holder.
#[test]
fn releases_nothing_through_a_slot_swapped_for_a_link() {
    for terminate in [false, true] {
        let repo = Repo::new(&format!("swapped-{terminate}"));
        let outside = repo.outside(&["label"]);
        let mut holder = repo.holder("holder", &repo.until_go());
        let pid = format!("{}\n", holder.pid());
        fs::write(outside.join("pid"), &pid).expect("write the outside pid");
        fs::rename(repo.lock(), repo.0.path().join("aside")).expect("move the lock");
        symlink(&outside, repo.lock()).expect("plant the link");
        if terminate {
            holder.terminate();
        }
        repo.go();
        holder.finish();
        assert_eq!(fs::read_to_string(outside.join("pid")).ok(), Some(pid));
        assert!(outside.join("label").exists());
        assert!(repo.lock().is_symlink());
    }
}

#[test]
fn fails_at_once_when_the_lock_cannot_be_created() {
    let repo = Repo::new("unwritable");
    let git_dir = repo.dir().join(".git");
    fs::set_permissions(&git_dir, fs::Permissions::from_mode(0o555)).expect("lock .git");
    let code = repo.waiter(&mut repo.gl(&["true"])).finish();
    fs::set_permissions(&git_dir, fs::Permissions::from_mode(0o755)).expect("unlock .git");
    assert_eq!(code, 1);
    assert!(
        repo.read("err").contains("gate-lock: cannot create "),
        "{}",
        repo.read("err")
    );
}
