mod common;

use common::{executable, git, git_stdout, hook, run, write, Output, TempDir};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const ENV: &str = "VERIFY_SANDBOX=\"off\"\nSOURCE_EXTENSIONS=\"ts\"\nINSTALL_CMD=\"\"\nLINT_CMD=\"\"\nTYPECHECK_CMD=\"\"\nTEST_CMD=\"stub test\"\n";
// The `test` step logs its head, holds for STUB_SLEEP seconds, then logs its end.
const STUB: &str = "#!/bin/bash
id=$(git rev-parse --short HEAD)
echo \"start $id\" >>\"$STUB_CALLS\"
sleep \"${STUB_SLEEP:-0.3}\"
echo \"end $id\" >>\"$STUB_CALLS\"
if [ -n \"${STUB_DROP:-}\" ]; then rm -f \"$STUB_DROP/$(git rev-parse HEAD)\"; fi
";

struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    heads: Vec<String>,
}

impl Fixture {
    fn new(test: &str, slots: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let main = root.join("main");
        executable(&root.join("bin/stub"), STUB);
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&root, &["init", "-q", "-b", "main", "main"]);
        let url = root.join("origin.git").display().to_string();
        git(&main, &["remote", "add", "origin", &url]);
        write(
            &main.join(".claude/project.env"),
            &format!("{ENV}GATE_SLOTS=\"{slots}\"\n"),
        );
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "a"]);
        git(&main, &["push", "-q", "origin", "main"]);
        let heads = (1..=3)
            .map(|n| {
                git(&main, &["checkout", "-q", "-b", &format!("h{n}"), "main"]);
                write(&main.join(format!("f{n}.txt")), "x\n");
                git(&main, &["add", "-A"]);
                git(&main, &["commit", "-qm", &format!("h{n}")]);
                git_stdout(&main, &["rev-parse", "HEAD"])
            })
            .collect();
        git(&main, &["checkout", "-q", "main"]);
        Fixture { tmp, main, heads }
    }

    fn root(&self) -> PathBuf {
        self.tmp
            .path()
            .canonicalize()
            .expect("resolve the temp dir")
    }

    fn queue(&self, verb: &str, args: &[&str]) -> Command {
        let path = std::env::var("PATH").unwrap_or_default();
        let mut command = hook("verify-queue");
        command
            .arg(verb)
            .args(args)
            .current_dir(&self.main)
            .env("VERIFY_SANDBOX", "off")
            .env(
                "PATH",
                format!("{}:{path}", self.root().join("bin").display()),
            )
            .env("STUB_CALLS", self.root().join("calls"))
            .env("AGENT_WORK", self.root().join("work"));
        command
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.root().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    /// The most verifies the stub saw running at once.
    fn peak(&self) -> usize {
        let (mut now, mut peak) = (0usize, 0usize);
        for call in self.calls() {
            if call.starts_with("start") {
                now += 1;
                peak = peak.max(now);
            } else {
                now -= 1;
            }
        }
        peak
    }

    /// Queue each head in a call of its own, a moment apart, so their order is the file order.
    fn add_all(&self) {
        for head in &self.heads {
            let out = run(&mut self.queue("add", &[head]), "");
            assert_eq!(out.code, 0, "{}", out.stderr);
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

fn lines(out: &Output) -> Vec<&str> {
    out.stdout.lines().collect()
}

#[test]
fn adds_lists_and_drops_heads() {
    let fixture = Fixture::new("vq-list", "1");
    let (a, b) = (&fixture.heads[0], &fixture.heads[1]);
    assert_eq!(run(&mut fixture.queue("add", &[a, b, a]), "").code, 0);
    let out = run(&mut fixture.queue("list", &[]), "");
    let mut listed = lines(&out);
    listed.sort();
    let mut want = [a.as_str(), b.as_str()];
    want.sort();
    assert_eq!(listed, want);
    assert_eq!(run(&mut fixture.queue("drop", &[a]), "").code, 0);
    let out = run(&mut fixture.queue("list", &[]), "");
    assert_eq!(lines(&out), [b.as_str()]);
    // A short id adds nothing, whatever else was named.
    let out = run(&mut fixture.queue("add", &[a, "abc1234"]), "");
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(
        lines(&run(&mut fixture.queue("list", &[]), "")),
        [b.as_str()]
    );
}

#[test]
fn refuses_in_a_worker_session() {
    let fixture = Fixture::new("vq-worker", "1");
    let out = run(fixture.queue("list", &[]).env("AGENT_WORKER", "w-1"), "");
    assert_eq!(out.code, 2, "{}", out.stderr);
}

#[test]
fn runs_one_verify_at_a_time_with_one_slot() {
    let fixture = Fixture::new("vq-one", "1");
    fixture.add_all();
    let out = run(&mut fixture.queue("run", &[]), "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(fixture.peak(), 1);
    assert_eq!(lines(&out).len(), 3, "{}", out.stdout);
    for head in &fixture.heads {
        let want = format!("{}: verify: tree ", &head[..7]);
        assert!(out.stdout.contains(&want), "{want}: {}", out.stdout);
    }
    let out = run(&mut fixture.queue("list", &[]), "");
    assert_eq!(out.stdout, "");
    // Each result is also a line of the lead's inbox, once.
    let inbox = fs::read_to_string(fixture.root().join("work/lead-inbox.txt")).unwrap_or_default();
    assert_eq!(inbox.lines().count(), 3, "{inbox}");
    for head in &fixture.heads {
        let want = format!("VERIFY {} green verify: tree ", &head[..7]);
        assert!(inbox.contains(&want), "{want}: {inbox}");
    }
}

/// The entries of every `gate-lock.queue` folder under `dir`: the verifies waiting for a slot.
fn waiters(dir: &std::path::Path, depth: usize) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| entry.path().is_dir() && depth > 0)
        .map(|entry| {
            let path = entry.path();
            if entry.file_name() == "gate-lock.queue" {
                fs::read_dir(&path).map_or(0, |names| names.count())
            } else {
                waiters(&path, depth - 1)
            }
        })
        .sum()
}

#[test]
fn runs_up_to_gate_slots_verifies_at_once() {
    let fixture = Fixture::new("vq-two", "2");
    fixture.add_all();
    // The runner's own cap, seen in the gate lock: a third verify started too early would sit
    // in its queue while two hold the slots, and the stub's log cannot show that.
    let (out, waiting) = std::thread::scope(|scope| {
        let runner = scope.spawn(|| {
            let mut command = fixture.queue("run", &[]);
            run(command.env("STUB_SLEEP", "3"), "")
        });
        let started = Instant::now();
        while fixture
            .calls()
            .iter()
            .filter(|call| call.starts_with("start"))
            .count()
            < 2
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "two verifies did not begin"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(500));
        let waiting = waiters(&fixture.root().join("work"), 4);
        (runner.join().expect("the run"), waiting)
    });
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(waiting, 0);
    assert_eq!(fixture.peak(), 2, "{:?}", fixture.calls());
    assert_eq!(lines(&out).len(), 3, "{}", out.stdout);
}

#[test]
fn a_head_added_again_after_its_verdict_runs_again() {
    let fixture = Fixture::new("vq-readd", "1");
    let (a, b) = (fixture.heads[0].clone(), fixture.heads[1].clone());
    assert_eq!(run(&mut fixture.queue("add", &[&a]), "").code, 0);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(run(&mut fixture.queue("add", &[&b]), "").code, 0);
    let out = std::thread::scope(|scope| {
        let runner = scope.spawn(|| {
            let mut command = fixture.queue("run", &[]);
            run(command.env("STUB_SLEEP", "1.5"), "")
        });
        let started = Instant::now();
        // The cap is one, so the second head starting means the first has its verdict: queue it
        // again while the second runs.
        while fixture
            .calls()
            .iter()
            .filter(|call| call.starts_with("start"))
            .count()
            < 2
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "the second verify did not begin"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(run(&mut fixture.queue("add", &[&a]), "").code, 0);
        runner.join().expect("the run")
    });
    assert_eq!(out.code, 0, "{}", out.stderr);
    let starts = fixture
        .calls()
        .iter()
        .filter(|c| c.starts_with("start"))
        .count();
    assert_eq!(starts, 3, "{:?}", fixture.calls());
}

#[test]
fn a_head_dropped_as_its_verify_ends_is_not_printed() {
    let fixture = Fixture::new("vq-drop-late", "1");
    let head = &fixture.heads[0];
    assert_eq!(run(&mut fixture.queue("add", &[head]), "").code, 0);
    // The stub drops its own head as its last act, so the head leaves the queue just as its
    // verify ends. Whether the runner reads the queue (and so sees the drop) before the verdict
    // comes in is down to timing, and the verify's own wrap-up usually lets it. Pinning the
    // check before the print needs a hook in the runner, so this test passes without that check
    // most of the time; it never fails with it.
    let queue = fixture.root().join("work/verify-queue/queue");
    let mut command = fixture.queue("run", &[]);
    let out = run(command.env("STUB_DROP", &queue), "");
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
    let inbox = fs::read_to_string(fixture.root().join("work/lead-inbox.txt")).unwrap_or_default();
    assert_eq!(inbox, "", "a dropped head writes no line");
}

#[test]
fn an_empty_queue_runs_to_nothing() {
    let fixture = Fixture::new("vq-empty", "1");
    let out = run(&mut fixture.queue("run", &[]), "");
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
}

#[test]
fn a_red_head_prints_its_verdict_and_fails_the_run() {
    let fixture = Fixture::new("vq-red", "1");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}GATE_SLOTS=\"1\"\nTEST_CMD=\"false\"\n"),
    );
    let _ = fs::remove_file(fixture.root().join("calls"));
    let head = &fixture.heads[0];
    assert_eq!(run(&mut fixture.queue("add", &[head]), "").code, 0);
    let out = run(&mut fixture.queue("run", &[]), "");
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert_eq!(lines(&out), [format!("{}: verify: red: false", &head[..7])]);
    let inbox = fs::read_to_string(fixture.root().join("work/lead-inbox.txt")).unwrap_or_default();
    let want = format!("VERIFY {} red verify: red: false\n", &head[..7]);
    assert_eq!(inbox, want);
}

#[test]
fn a_long_verdict_reaches_the_inbox_cut_to_200_characters() {
    let fixture = Fixture::new("vq-long", "1");
    // The step's own text is in its red line: 300 characters of it.
    let step = format!("false #{}", "x".repeat(300));
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}GATE_SLOTS=\"1\"\nTEST_CMD=\"{step}\"\n"),
    );
    let head = &fixture.heads[0];
    assert_eq!(run(&mut fixture.queue("add", &[head]), "").code, 0);
    let out = run(&mut fixture.queue("run", &[]), "");
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert!(
        out.stdout.contains(&step),
        "the screen holds the whole line"
    );
    let inbox = fs::read_to_string(fixture.root().join("work/lead-inbox.txt")).unwrap_or_default();
    let prefix = format!("VERIFY {} red ", &head[..7]);
    let line = inbox.strip_suffix('\n').expect("one whole line");
    let verdict = line.strip_prefix(&prefix).expect("the VERIFY prefix");
    assert!(!line.contains('\n'), "{line}");
    assert_eq!(verdict.chars().count(), 200, "{line}");
}

#[test]
fn a_dropped_running_head_is_stopped_and_not_printed() {
    let fixture = Fixture::new("vq-drop", "1");
    fixture.add_all();
    let dropped = fixture.heads[0].clone();
    let out = std::thread::scope(|scope| {
        let runner = scope.spawn(|| {
            let mut command = fixture.queue("run", &[]);
            run(command.env("STUB_SLEEP", "30"), "")
        });
        let started = Instant::now();
        while !fixture.calls().iter().any(|call| call.starts_with("start")) {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "no verify began"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        let first = fixture.calls()[0].clone();
        assert!(
            dropped.starts_with(first.trim_start_matches("start ")),
            "{first}"
        );
        // Dropping every head ends the run once the running one is stopped.
        for head in &fixture.heads {
            assert_eq!(run(&mut fixture.queue("drop", &[head]), "").code, 0);
        }
        runner.join().expect("the run")
    });
    assert_eq!(out.stdout, "", "{}", out.stderr);
    assert!(
        !fixture.calls().iter().any(|call| call.starts_with("end")),
        "{:?}",
        fixture.calls()
    );
}

#[test]
fn a_second_run_refuses_while_one_runs() {
    let fixture = Fixture::new("vq-lock", "1");
    fixture.add_all();
    std::thread::scope(|scope| {
        let runner = scope.spawn(|| {
            let mut command = fixture.queue("run", &[]);
            run(command.env("STUB_SLEEP", "2"), "")
        });
        let started = Instant::now();
        while !fixture.calls().iter().any(|call| call.starts_with("start")) {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "no verify began"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        let second = run(&mut fixture.queue("run", &[]), "");
        assert_eq!(second.code, 2, "{}", second.stderr);
        // The refusal names the first run's pid, which the lock file holds.
        let named = second
            .stderr
            .split("a run is already going (pid ")
            .nth(1)
            .and_then(|rest| rest.split(')').next())
            .unwrap_or_default()
            .to_owned();
        assert!(
            !named.is_empty() && named.bytes().all(|b| b.is_ascii_digit()),
            "{}",
            second.stderr
        );
        assert_eq!(runner.join().expect("the run").code, 0);
    });
}

#[test]
fn a_run_after_a_killed_runner_takes_the_lock() {
    let fixture = Fixture::new("vq-kill", "1");
    fixture.add_all();
    let mut command = fixture.queue("run", &[]);
    let mut runner = command
        .env("STUB_SLEEP", "2")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the run");
    let started = Instant::now();
    while !fixture.calls().iter().any(|call| call.starts_with("start")) {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "no verify began"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // SIGKILL leaves the lock file behind and no chance to clean up; the kernel drops the lock.
    runner.kill().expect("kill the runner");
    runner.wait().expect("reap the runner");
    assert!(fixture
        .root()
        .join("work/verify-queue/runner.lock")
        .exists());
    let out = run(&mut fixture.queue("run", &[]), "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(lines(&out).len(), fixture.heads.len(), "{}", out.stdout);
}
