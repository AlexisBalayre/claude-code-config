mod common;

use common::{head_state, hook, path_with, ready_pr, run, with_checks, LeadRepo, Output};
use serde_json::json;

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
    common::write(&fixture.tmp.path().join("work/watch.beat"), "1\n");
    let stale = fixture.board(&[]);
    assert!(stale.stdout.contains("WATCH down"), "{}", stale.text());
    // No gh fixture: every call fails, so the cycle writes no new beat.
    std::fs::remove_file(fixture.tmp.path().join("gh/pr-list.json")).expect("remove the list");
    watch_once(&fixture);
    let beat = std::fs::read_to_string(fixture.tmp.path().join("work/watch.beat")).expect("beat");
    assert_eq!(beat, "1\n");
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

#[test]
fn a_second_watch_exits_at_once_and_leaves_the_first_running() {
    let fixture = LeadRepo::new("watch-lock");
    serve(&fixture);
    let looping = || {
        let mut command = hook("watch");
        command
            .current_dir(&fixture.repo)
            .env("PATH", path_with(&[&fixture.tmp.path().join("bin")]))
            .env("AGENT_WORK", fixture.tmp.path().join("work"))
            .env("WATCH_SECS", "3600")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command.spawn().expect("spawn the watch")
    };
    let beat = fixture.tmp.path().join("work/watch.beat");
    let mut first = looping();
    let started = std::time::Instant::now();
    while !beat.exists() {
        assert!(started.elapsed().as_secs() < 60, "the first beat");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let mut second = looping();
    let mut code = None;
    for _ in 0..200 {
        if let Some(status) = second.try_wait().expect("wait") {
            code = status.code();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let alive = first.try_wait().expect("wait").is_none();
    let _ = first.kill();
    let _ = second.kill();
    let _ = first.wait();
    let _ = second.wait();
    assert_eq!(code, Some(0), "the second watch must exit 0");
    assert!(alive, "the first watch must keep running");
}

#[test]
fn a_stopped_watch_ends_with_its_command_and_between_cycles() {
    use std::os::unix::process::ExitStatusExt;
    let fixture = LeadRepo::new("watch-stop");
    serve(&fixture);
    let work = fixture.tmp.path().join("work");
    let start = || {
        let mut command = hook("watch");
        command
            .current_dir(&fixture.repo)
            .env("PATH", path_with(&[&fixture.tmp.path().join("bin")]))
            .env("AGENT_WORK", &work)
            .env("WATCH_SECS", "3600")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command.spawn().expect("spawn the watch")
    };
    let wait_for = |what: &str, done: &mut dyn FnMut() -> bool| {
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed().as_secs() < 20, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    let kill = |args: &[&str]| {
        let mut command = std::process::Command::new("kill");
        command.args(args).stderr(std::process::Stdio::null());
        command.status().expect("run kill").success()
    };
    let stop = |watch: &mut std::process::Child| {
        assert!(kill(&[&watch.id().to_string()]));
        let mut ended = None;
        wait_for("the watch ends", &mut || {
            ended = watch.try_wait().expect("wait");
            ended.is_some()
        });
        assert_eq!(ended.and_then(|status| status.signal()), Some(15));
    };

    let beat = work.join("watch.beat");
    let mut sleeping = start();
    wait_for("the first beat", &mut || beat.exists());
    stop(&mut sleeping);

    let pid_file = fixture.tmp.path().join("gh.pid");
    common::executable(
        &fixture.tmp.path().join("bin/gh"),
        &format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",
            pid_file.display()
        ),
    );
    let mut waiting = start();
    let gh = || std::fs::read_to_string(&pid_file).unwrap_or_default();
    wait_for("gh starts", &mut || gh().ends_with('\n'));
    stop(&mut waiting);
    wait_for("gh ends with the watch", &mut || {
        !kill(&["-0", gh().trim()])
    });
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
    assert!(!work.join("watch.beat").exists(), "no beat after a failure");
}

#[test]
fn the_cycle_length_comes_from_the_main_checkouts_project_env() {
    let fixture = LeadRepo::new("watch-secs");
    serve(&fixture);
    common::write(
        &fixture.tmp.path().join("work/watch.beat"),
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
    common::write(&work.join("watch.beat"), "1\n");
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
    common::write(&work.join("watch.beat"), &format!("{} 300\n", now() - 200));
    let out = fixture.board(&[]);
    assert!(!out.stdout.contains("WATCH"), "{}", out.text());
    common::write(&work.join("watch.beat"), &format!("{} 300\n", now() - 1000));
    let out = fixture.board(&[]);
    assert!(out.stdout.contains("WATCH down"), "{}", out.text());
}

#[test]
fn a_cycle_writes_its_length_into_the_beat() {
    let fixture = LeadRepo::new("watch-beat-write");
    serve(&fixture);
    assert_eq!(watch_once(&fixture).code, 0);
    let beat = std::fs::read_to_string(fixture.tmp.path().join("work/watch.beat")).expect("beat");
    assert!(beat.trim_end().ends_with(" 60"), "{beat}");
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
