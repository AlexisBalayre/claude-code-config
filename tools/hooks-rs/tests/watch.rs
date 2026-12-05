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
