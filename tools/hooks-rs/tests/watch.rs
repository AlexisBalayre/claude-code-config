mod common;

use common::{head_state, hook, path_with, ready_pr, run, with_checks, LeadRepo, Output};
use serde_json::json;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn inbox(fixture: &LeadRepo) -> String {
    std::fs::read_to_string(fixture.tmp.path().join("work/lead-inbox.txt")).unwrap_or_default()
}

fn watch_once(fixture: &LeadRepo) -> Output {
    let mut command = hook("watch");
    command
        .arg("--once")
        .current_dir(&fixture.repo)
        .env("PATH", path_with(&[&fixture.tmp.path().join("bin")]))
        .env("AGENT_WORK", fixture.tmp.path().join("work"));
    run(&mut command, "")
}

/// Serve one open PR that is ready, and one already merged, both through the one list the fake
/// gh has.
fn serve(fixture: &LeadRepo) {
    let state = with_checks(
        head_state("SUCCESS", "no blocking issues", &[]),
        json!([{
            "__typename": "CheckRun",
            "name": "test",
            "status": "COMPLETED",
            "conclusion": "SUCCESS",
            "checkSuite": {"workflowRun": {"event": "pull_request", "workflow": {"name": "CI"}}},
        }]),
    );
    let mut merged = ready_pr(2, &fixture.head);
    merged["state"] = "MERGED".into();
    merged["mergeCommit"] = json!({"oid": "sha2"});
    fixture.serve(&[ready_pr(1, &fixture.head), merged], &state);
}

#[test]
fn appends_a_new_merge_and_a_new_action_once() {
    let fixture = LeadRepo::new("watch-once");
    serve(&fixture);
    let first = watch_once(&fixture);
    assert_eq!(first.code, 0, "{}", first.text());
    let after_first = inbox(&fixture);
    assert!(
        after_first.contains("MERGED 2 feature/issue-2 sha2\n"),
        "{after_first}"
    );
    let ready = format!("#1 ready {}\n", &fixture.head[..7]);
    assert!(after_first.contains(&ready), "{after_first}");
    // Nothing changed: the second cycle adds nothing.
    let second = watch_once(&fixture);
    assert_eq!(second.code, 0, "{}", second.text());
    assert_eq!(inbox(&fixture), after_first);
}

#[test]
fn appends_nothing_when_nothing_is_open_or_merged() {
    let fixture = LeadRepo::new("watch-quiet");
    fixture.serve(&[], &head_state("SUCCESS", "x", &[]));
    let out = watch_once(&fixture);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(inbox(&fixture), "");
}

#[test]
fn an_old_beat_or_a_failing_cycle_leaves_the_watch_down() {
    let fixture = LeadRepo::new("watch-stale");
    serve(&fixture);
    common::write(&fixture.tmp.path().join("work/logs/watch.beat"), "1\n");
    let stale = fixture.board(&[]);
    assert!(stale.stdout.contains("WATCH down"), "{}", stale.text());
    // No gh fixture: every call fails, so the cycle writes no new beat.
    std::fs::remove_file(fixture.tmp.path().join("gh/pr-list.json")).expect("remove the list");
    let out = watch_once(&fixture);
    assert!(out.stderr.contains("merge-poll: "), "{}", out.text());
    assert!(out.stderr.contains("board: "), "{}", out.text());
    let beat =
        std::fs::read_to_string(fixture.tmp.path().join("work/logs/watch.beat")).expect("beat");
    assert_eq!(beat, "1\n");
}

/// The first pass of a new watch beats before its commands; after a failure, no pass does until
/// one succeeds.
#[test]
fn a_failing_watch_stops_beating_until_a_cycle_succeeds() {
    let fixture = LeadRepo::new("watch-failing-loop");
    let state = head_state("SUCCESS", "x", &[]);
    fixture.serve(&[], &state);
    // No gh fixture: every call fails.
    std::fs::remove_file(fixture.tmp.path().join("gh/pr-list.json")).expect("remove the list");
    let beat = fixture.tmp.path().join("work/logs/watch.beat");
    let log = fixture.tmp.path().join("watch.log");
    let mut watch = looping(&fixture)
        .env("WATCH_SECS", "2")
        .stderr(std::fs::File::create(&log).expect("create the log"))
        .spawn()
        .expect("spawn the watch");
    let failures = || {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        text.matches("merge-poll: ").count()
    };
    wait_for("the first failure", &mut || failures() > 0);
    let first = beat.exists();
    // Any later beat would replace this.
    common::write(&beat, "1\n");
    wait_for("the third cycle", &mut || failures() > 2);
    let read = || std::fs::read_to_string(&beat).unwrap_or_default();
    let third = read();

    fixture.serve(&[], &state);
    wait_for("a successful cycle", &mut || read().ends_with(" 2\n"));
    let success = read();
    // The next cycle's gh never returns, so a new beat can only come before a command.
    let pid_file = fixture.tmp.path().join("gh.pid");
    common::executable(
        &fixture.tmp.path().join("bin/gh"),
        &format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
            pid_file.display()
        ),
    );
    wait_for("gh starts", &mut || pid_file.exists());
    let during = read();
    stop(&mut watch, libc::SIGTERM);

    assert!(first, "a new watch beats before its first command");
    assert_eq!(third, "1\n", "no beat while it fails");
    assert_ne!(during, success, "a beat before the command again");
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[test]
fn an_interrupted_append_gets_a_newline_before_the_next_line() {
    let fixture = LeadRepo::new("watch-fragment");
    serve(&fixture);
    common::write(
        &fixture.tmp.path().join("work/lead-inbox.txt"),
        "MERGED 9 feature/is",
    );
    assert_eq!(watch_once(&fixture).code, 0);
    let text = inbox(&fixture);
    assert!(text.starts_with("MERGED 9 feature/is\n"), "{text}");
    assert!(text.contains("#1 ready "), "{text}");
}

/// The watch as a loop, with the three signals that stop it reset: a runner started in the
/// background ignores SIGINT, and the watch would inherit that.
fn looping(fixture: &LeadRepo) -> Command {
    let mut command = hook("watch");
    command
        .current_dir(&fixture.repo)
        .env("PATH", path_with(&[&fixture.tmp.path().join("bin")]))
        .env("AGENT_WORK", fixture.tmp.path().join("work"))
        .env("WATCH_SECS", "3600")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: signal is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    command
}

fn wait_for(what: &str, done: &mut dyn FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed().as_secs() < 60, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Send `signal` to `pid`, and say whether it was there; 0 only asks.
fn send(signal: libc::c_int, pid: u32) -> bool {
    let pid = libc::pid_t::try_from(pid).expect("a pid");
    unsafe { libc::kill(pid, signal) == 0 }
}

/// Send `signal` to the watch, and check that it dies of it.
fn stop(watch: &mut Child, signal: libc::c_int) {
    assert!(send(signal, watch.id()));
    let mut ended = None;
    wait_for("the watch ends", &mut || {
        ended = watch.try_wait().expect("wait");
        ended.is_some()
    });
    assert_eq!(ended.and_then(|status| status.signal()), Some(signal));
}

#[test]
fn a_second_watch_exits_at_once_and_leaves_the_first_running() {
    let fixture = LeadRepo::new("watch-lock");
    serve(&fixture);
    let beat = fixture.tmp.path().join("work/logs/watch.beat");
    let mut first = looping(&fixture).spawn().expect("spawn the watch");
    wait_for("the first beat", &mut || beat.exists());
    let mut second = looping(&fixture).spawn().expect("spawn the watch");
    let mut code = None;
    for _ in 0..200 {
        if let Some(status) = second.try_wait().expect("wait") {
            code = status.code();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let alive = first.try_wait().expect("wait").is_none();
    let _ = second.kill();
    let _ = second.wait();
    assert!(alive, "the first watch must keep running");
    // SIGTERM, so it ends the command it is running: SIGKILL would orphan it.
    stop(&mut first, libc::SIGTERM);
    assert_eq!(code, Some(0), "the second watch must exit 0");
}

#[test]
fn a_stopped_watch_ends_with_its_command_and_between_cycles() {
    let fixture = LeadRepo::new("watch-stop");
    serve(&fixture);

    // Between cycles, under a caller that ignores SIGHUP: it stays ignored. The wait is for the
    // inbox: a new watch beats before its first command.
    let mut command = looping(&fixture);
    // SAFETY: signal is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut sleeping = command.spawn().expect("spawn the watch");
    wait_for("the first cycle", &mut || {
        inbox(&fixture).contains("#1 ready ")
    });
    assert!(send(libc::SIGHUP, sleeping.id()));
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        sleeping.try_wait().expect("wait").is_none(),
        "SIGHUP ignored"
    );
    stop(&mut sleeping, libc::SIGTERM);

    let pid_file = fixture.tmp.path().join("gh.pid");
    common::executable(
        &fixture.tmp.path().join("bin/gh"),
        &format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
            pid_file.display()
        ),
    );
    let gh = || std::fs::read_to_string(&pid_file).unwrap_or_default();
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let _ = std::fs::remove_file(&pid_file);
        let mut waiting = looping(&fixture).spawn().expect("spawn the watch");
        wait_for("gh starts", &mut || gh().ends_with('\n'));
        let pid: u32 = gh().trim().parse().expect("the pid of gh");
        stop(&mut waiting, signal);
        // Well before the sleep would end by itself.
        let stopped = Instant::now();
        wait_for("gh ends with the watch", &mut || !send(0, pid));
        assert!(stopped.elapsed().as_secs() < 10, "gh outlived the watch");
    }
}

#[test]
fn the_record_does_not_move_when_the_inbox_cannot_be_written() {
    let fixture = LeadRepo::new("watch-append-fails");
    serve(&fixture);
    let work = fixture.tmp.path().join("work");
    // A directory where the inbox file should be: the append fails.
    std::fs::create_dir_all(work.join("lead-inbox.txt")).expect("block the inbox");
    let out = fixture.board(&["--changes", "--append"]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(!work.join("board-seen.txt").exists(), "{}", out.text());
    assert_eq!(watch_once(&fixture).code, 0);
    assert!(
        !work.join("logs/watch.beat").exists(),
        "no beat after a failure"
    );
}

#[test]
fn the_cycle_length_comes_from_the_main_checkouts_project_env() {
    let fixture = LeadRepo::new("watch-secs");
    serve(&fixture);
    common::write(
        &fixture.tmp.path().join("work/logs/watch.beat"),
        &format!("{}\n", now() - 500),
    );
    assert!(fixture.board(&[]).stdout.contains("WATCH down"));
    common::write(
        &fixture.repo.join(".claude/project.env"),
        "WATCH_SECS=1000\n",
    );
    let out = fixture.board(&[]);
    assert!(!out.stdout.contains("WATCH"), "{}", out.text());
}

#[test]
fn the_board_is_silent_about_the_watch_with_no_pr_and_no_worker() {
    let fixture = LeadRepo::new("watch-silent");
    fixture.serve(&[], &head_state("SUCCESS", "x", &[]));
    let out = fixture.board(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!out.stdout.contains("WATCH"), "{}", out.text());
}

#[test]
fn a_dead_watch_reaches_the_inbox_once_per_outage() {
    let fixture = LeadRepo::new("watch-outage");
    serve(&fixture);
    let work = fixture.tmp.path().join("work");
    std::fs::create_dir_all(fixture.repo.join(".worktrees/issue-1")).expect("a worker");
    let first = fixture.board(&["--inbox"]);
    assert_eq!(first.code, 0, "{}", first.text());
    assert_eq!(
        first.stdout,
        "WATCH down: run claude-hooks workers to restart its window\n"
    );
    // The same outage prints nothing again.
    assert_eq!(fixture.board(&["--inbox"]).stdout, "");
    // A beat ends it, and the next outage prints again.
    assert_eq!(watch_once(&fixture).code, 0);
    let _ = fixture.board(&["--inbox"]);
    assert!(!work.join("logs/watch-down").exists());
    common::write(&work.join("logs/watch.beat"), "1\n");
    let again = fixture.board(&["--inbox"]);
    assert!(again.stdout.contains("WATCH down"), "{}", again.text());
}

#[test]
fn a_stub_flag_a_worker_plants_does_not_hide_the_notice() {
    let fixture = LeadRepo::new("watch-stub");
    serve(&fixture);
    let work = fixture.tmp.path().join("work");
    std::fs::create_dir_all(fixture.repo.join(".worktrees/issue-1")).expect("a worker");
    common::write(&work.join("watch-down.flag"), "");
    let out = fixture.board(&["--inbox"]);
    assert!(out.stdout.contains("WATCH down"), "{}", out.text());
}

#[test]
fn the_beat_carries_the_writers_cycle_so_the_reader_environment_cannot_split_them() {
    let fixture = LeadRepo::new("watch-beat-secs");
    serve(&fixture);
    let work = fixture.tmp.path().join("work");
    // The reader's cycle is the default 60 s; the beat says its writer ran every 300 s.
    let beat = work.join("logs/watch.beat");
    common::write(&beat, &format!("{} 300\n", now() - 200));
    let out = fixture.board(&[]);
    assert!(!out.stdout.contains("WATCH"), "{}", out.text());
    common::write(&beat, &format!("{} 300\n", now() - 1000));
    let out = fixture.board(&[]);
    assert!(out.stdout.contains("WATCH down"), "{}", out.text());
}

/// A command may take 300 s, so a beat stands that long and one cycle more, or three cycles.
#[test]
fn the_watch_is_down_only_past_a_commands_limit() {
    let fixture = LeadRepo::new("watch-limit-beat");
    serve(&fixture);
    let beat = fixture.tmp.path().join("work/logs/watch.beat");
    for (age, secs, down) in [
        (330, 60, false),
        (420, 60, true),
        // Three cycles, past the limit plus one.
        (700, 300, false),
    ] {
        common::write(&beat, &format!("{} {secs}\n", now() - age));
        let out = fixture.board(&[]);
        assert_eq!(
            out.stdout.contains("WATCH down"),
            down,
            "{age} {secs}: {}",
            out.text()
        );
    }
}

#[test]
fn a_cycle_writes_its_length_into_the_beat() {
    let fixture = LeadRepo::new("watch-beat-write");
    serve(&fixture);
    assert_eq!(watch_once(&fixture).code, 0);
    let beat =
        std::fs::read_to_string(fixture.tmp.path().join("work/logs/watch.beat")).expect("beat");
    assert!(beat.trim_end().ends_with(" 60"), "{beat}");
}

/// A new beat is a new file renamed over the last one, so a reader never finds it emptied.
#[test]
fn a_beat_leaves_the_one_a_reader_holds_whole() {
    let fixture = LeadRepo::new("watch-held");
    serve(&fixture);
    let logs = fixture.tmp.path().join("work/logs");
    common::write(&logs.join("watch.beat"), "1\n");
    let held = std::fs::File::open(logs.join("watch.beat")).expect("open the beat");
    assert_eq!(watch_once(&fixture).code, 0);
    assert_eq!(std::io::read_to_string(held).expect("read"), "1\n");
    let beat = std::fs::read_to_string(logs.join("watch.beat")).expect("beat");
    assert!(beat.ends_with(" 60\n"), "{beat}");
    let names: Vec<_> = std::fs::read_dir(&logs)
        .expect("list logs/")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, ["watch.beat"], "no temporary file stays");
}

#[test]
fn a_beat_is_not_written_through_a_link_at_its_path() {
    let fixture = LeadRepo::new("watch-link");
    serve(&fixture);
    let target = fixture.tmp.path().join("target");
    common::write(&target, "kept\n");
    let beat = fixture.tmp.path().join("work/logs/watch.beat");
    std::fs::create_dir_all(beat.parent().expect("logs/")).expect("create logs/");
    std::os::unix::fs::symlink(&target, &beat).expect("plant the link");
    assert_eq!(watch_once(&fixture).code, 0);
    assert_eq!(std::fs::read_to_string(&target).expect("target"), "kept\n");
    let planted = std::fs::symlink_metadata(&beat).expect("beat");
    assert!(planted.is_file(), "the beat replaces the link");
}

#[test]
fn a_beat_is_not_written_through_a_linked_log_folder() {
    let fixture = LeadRepo::new("watch-logs-link");
    serve(&fixture);
    let elsewhere = fixture.tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("make the folder");
    let work = fixture.tmp.path().join("work");
    std::fs::create_dir_all(&work).expect("make the state directory");
    std::os::unix::fs::symlink(&elsewhere, work.join("logs")).expect("plant the link");
    let out = watch_once(&fixture);
    assert!(out.stderr.contains("logs/watch.beat: "), "{}", out.text());
    assert!(!elsewhere.join("watch.beat").exists(), "{}", out.text());
}

#[test]
fn a_worker_with_no_pr_sees_the_watch_down_on_the_screen() {
    let fixture = LeadRepo::new("watch-worker-screen");
    fixture.serve(&[], &head_state("SUCCESS", "x", &[]));
    std::fs::create_dir_all(fixture.repo.join(".worktrees/issue-1")).expect("a worker");
    let out = fixture.board(&[]);
    assert!(out.stdout.contains("WATCH down"), "{}", out.text());
}

#[test]
fn the_board_says_when_the_watch_is_down() {
    let fixture = LeadRepo::new("watch-down");
    serve(&fixture);
    let before = fixture.board(&[]);
    assert!(before.stdout.contains("WATCH down"), "{}", before.text());
    assert_eq!(watch_once(&fixture).code, 0);
    let after = fixture.board(&[]);
    assert!(!after.stdout.contains("WATCH down"), "{}", after.text());
}
