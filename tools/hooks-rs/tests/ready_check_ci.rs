mod common;

use common::ReadyCheck;
use serde_json::{json, Value};

fn check_run(workflow: &str, name: &str, status: &str, conclusion: &str) -> Value {
    json!({
        "__typename": "CheckRun",
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "checkSuite": {"workflowRun": {"event": "pull_request", "workflow": {"name": workflow}}},
    })
}

/// A completed run of the check `W` / `job` that ran from `start` to `end`, minutes past ten.
fn run_over(start: u8, end: u8, conclusion: &str) -> Value {
    let mut run = check_run("W", "job", "COMPLETED", conclusion);
    run["startedAt"] = json!(format!("2026-10-29T10:{start:02}:00Z"));
    run["completedAt"] = json!(format!("2026-10-29T10:{end:02}:00Z"));
    run
}

/// A one-minute run of the check `W` / `job` that started at `minute` past ten.
fn run_at(minute: u8, conclusion: &str) -> Value {
    run_over(minute, minute + 1, conclusion)
}

/// A one-minute run of `W` / `job` that a review of the PR started at `minute` past ten.
fn review_run_at(minute: u8, conclusion: &str) -> Value {
    let mut run = run_at(minute, conclusion);
    run["checkSuite"]["workflowRun"]["event"] = json!("pull_request_review");
    run
}

fn failed_size() -> Value {
    check_run("PR Size", "PR size", "COMPLETED", "FAILURE")
}

#[test]
fn fails_a_failed_check_run() {
    let fixture = ReadyCheck::new("rc-failed").with_checks(json!([
        check_run("CI", "lint", "COMPLETED", "SUCCESS"),
        check_run("CI", "test", "COMPLETED", "FAILURE"),
    ]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 2 check runs are red or pending: test=FAILURE"]
    );
}

#[test]
fn fails_a_pending_check_run() {
    let fixture = ReadyCheck::new("rc-pending").with_checks(json!([check_run(
        "CI",
        "test",
        "IN_PROGRESS",
        ""
    )]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: test=PENDING"]
    );
}

#[test]
fn counts_skipped_and_neutral_runs_as_green() {
    let fixture = ReadyCheck::new("rc-green").with_checks(json!([
        check_run("CI", "lint", "COMPLETED", "SKIPPED"),
        check_run("CI", "test", "COMPLETED", "NEUTRAL"),
    ]));
    assert_eq!(
        fixture.rows("checks"),
        ["PASS checks: all 2 check runs are green"]
    );
}

#[test]
fn forgives_a_cancelled_run_a_newer_run_started_before_it_ended() {
    let fixture = ReadyCheck::new("rc-rerun")
        .with_checks(json!([run_over(0, 6, "CANCELLED"), run_at(5, "SUCCESS")]));
    assert_eq!(
        fixture.rows("checks"),
        ["PASS checks: all 1 check runs are green"]
    );
}

#[test]
fn fails_a_cancelled_run_with_no_rerun() {
    let fixture = ReadyCheck::new("rc-cancelled").with_checks(json!([check_run(
        "W",
        "size",
        "COMPLETED",
        "CANCELLED"
    )]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: size=CANCELLED"]
    );
}

#[test]
fn fails_a_cancelled_run_a_newer_skipped_run_follows() {
    let fixture = ReadyCheck::new("rc-cancel-skip")
        .with_checks(json!([run_at(0, "CANCELLED"), run_at(5, "SKIPPED")]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: job=CANCELLED"]
    );
}

#[test]
fn fails_a_failed_run_a_newer_skipped_run_follows() {
    let fixture = ReadyCheck::new("rc-fail-skip")
        .with_checks(json!([run_at(0, "FAILURE"), run_at(5, "SKIPPED")]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: job=FAILURE"]
    );
}

#[test]
fn fails_a_failed_run_a_newer_run_from_another_event_passed() {
    let fixture = ReadyCheck::new("rc-fail-event")
        .with_checks(json!([run_at(0, "FAILURE"), review_run_at(5, "SUCCESS")]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: job=FAILURE"]
    );
}

#[test]
fn forgives_a_cancelled_run_a_newer_run_from_another_event_replaced() {
    let fixture = ReadyCheck::new("rc-cancel-event")
        .with_checks(json!([run_at(0, "CANCELLED"), review_run_at(5, "SUCCESS")]));
    assert_eq!(
        fixture.rows("checks"),
        ["PASS checks: all 1 check runs are green"]
    );
}

#[test]
fn leaves_a_commit_status_out_of_the_check_runs() {
    let fixture = ReadyCheck::new("rc-status-not-run").with_checks(json!([
        run_at(0, "SUCCESS"),
        {"__typename": "StatusContext", "state": "SUCCESS"},
    ]));
    assert_eq!(
        fixture.rows("checks"),
        ["PASS checks: all 1 check runs are green"]
    );
}

#[test]
fn fails_a_head_with_more_checks_than_were_read() {
    let mut fixture = ReadyCheck::new("rc-truncated").with_checks(json!([run_at(0, "SUCCESS")]));
    fixture.state["data"]["repository"]["object"]["statusCheckRollup"]["contexts"]["totalCount"] =
        json!(130);
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: only 1 of 130 checks were read"]
    );
}

#[test]
fn passes_a_failed_run_a_newer_run_of_the_check_passed() {
    let fixture = ReadyCheck::new("rc-fail-pass")
        .with_checks(json!([run_at(0, "FAILURE"), run_at(5, "SUCCESS")]));
    assert_eq!(
        fixture.rows("checks"),
        ["PASS checks: all 1 check runs are green"]
    );
}

#[test]
fn fails_a_failed_run_another_run_of_the_check_passed_beside() {
    let fixture = ReadyCheck::new("rc-beside")
        .with_checks(json!([run_over(0, 9, "FAILURE"), run_at(5, "SUCCESS")]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: job=FAILURE"]
    );
}

#[test]
fn fails_a_failed_run_that_started_with_a_passed_run_of_the_check() {
    let fixture = ReadyCheck::new("rc-together")
        .with_checks(json!([run_over(5, 5, "FAILURE"), run_at(5, "SUCCESS")]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: job=FAILURE"]
    );
}

#[test]
fn passes_a_failed_run_a_newer_run_started_the_moment_it_ended() {
    let fixture = ReadyCheck::new("rc-back-to-back")
        .with_checks(json!([run_over(0, 5, "FAILURE"), run_at(5, "SUCCESS")]));
    assert_eq!(
        fixture.rows("checks"),
        ["PASS checks: all 1 check runs are green"]
    );
}

#[test]
fn fails_a_passed_run_a_newer_cancelled_run_replaced() {
    let fixture = ReadyCheck::new("rc-pass-cancel")
        .with_checks(json!([run_at(0, "SUCCESS"), run_at(5, "CANCELLED")]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: job=CANCELLED"]
    );
}

#[test]
fn picks_the_newest_run_by_its_start_wherever_the_list_puts_it() {
    let fixture = ReadyCheck::new("rc-newest-first")
        .with_checks(json!([run_at(5, "SUCCESS"), run_at(0, "FAILURE")]));
    assert_eq!(
        fixture.rows("checks"),
        ["PASS checks: all 1 check runs are green"]
    );
}

#[test]
fn counts_a_check_as_pending_while_an_older_run_of_it_passed() {
    let fixture = ReadyCheck::new("rc-pass-pending").with_checks(json!([
        run_at(0, "SUCCESS"),
        check_run("W", "job", "QUEUED", ""),
    ]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: job=PENDING"]
    );
}

#[test]
fn counts_a_check_whose_runs_were_all_skipped_as_green() {
    let fixture = ReadyCheck::new("rc-all-skipped")
        .with_checks(json!([run_at(0, "SKIPPED"), run_at(5, "SKIPPED")]));
    assert_eq!(
        fixture.rows("checks"),
        ["PASS checks: all 1 check runs are green"]
    );
}

#[test]
fn fails_a_cancelled_run_when_only_another_workflow_reran_the_name() {
    let fixture = ReadyCheck::new("rc-other-workflow").with_checks(json!([
        check_run("V", "size", "COMPLETED", "CANCELLED"),
        check_run("W", "size", "COMPLETED", "SUCCESS"),
    ]));
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 2 check runs are red or pending: size=CANCELLED"]
    );
}

#[test]
fn fails_a_failed_pr_size_on_a_branch_not_waived() {
    let fixture = ReadyCheck::new("rc-size").with_checks(json!([failed_size()]));
    fixture.waive("feature/issue-12\n");
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: PR size=FAILURE"]
    );
}

#[test]
fn warns_on_a_failed_pr_size_of_a_waived_branch() {
    let fixture = ReadyCheck::new("rc-waived").with_checks(json!([failed_size()]));
    fixture.waive("feature/other\nfeature/issue-1\n");
    assert_eq!(
        fixture.rows("checks"),
        [
            "WARN checks: the size-waiver file lists this branch, so its failed PR size is left out",
            "PASS checks: all 0 check runs are green"
        ]
    );
}

#[test]
fn fails_a_failed_job_named_pr_size_of_another_workflow_on_a_waived_branch() {
    let fixture = ReadyCheck::new("rc-waived-workflow").with_checks(json!([check_run(
        "Other",
        "PR size",
        "COMPLETED",
        "FAILURE"
    )]));
    fixture.waive("feature/issue-1\n");
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: PR size=FAILURE"]
    );
}

#[test]
fn fails_another_failed_job_of_the_pr_size_workflow_on_a_waived_branch() {
    let fixture = ReadyCheck::new("rc-waived-job").with_checks(json!([check_run(
        "PR Size",
        "lint",
        "COMPLETED",
        "FAILURE"
    )]));
    fixture.waive("feature/issue-1\n");
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: lint=FAILURE"]
    );
}

#[test]
fn fails_a_cancelled_pr_size_on_a_waived_branch() {
    let fixture = ReadyCheck::new("rc-waived-cancel").with_checks(json!([check_run(
        "PR Size",
        "PR size",
        "COMPLETED",
        "CANCELLED"
    )]));
    fixture.waive("feature/issue-1\n");
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: PR size=CANCELLED"]
    );
}

#[test]
fn keeps_a_pr_size_still_running_on_a_waived_branch_pending() {
    // A run that has not started carries no real start, so the failed run sorts as the newest.
    let mut queued = check_run("PR Size", "PR size", "QUEUED", "");
    queued["startedAt"] = json!("0001-01-01T00:00:00Z");
    let mut failed = failed_size();
    failed["startedAt"] = json!("2026-10-29T10:00:00Z");
    let fixture = ReadyCheck::new("rc-waived-running").with_checks(json!([failed, queued]));
    fixture.waive("feature/issue-1\n");
    assert_eq!(
        fixture.rows("checks"),
        ["FAIL checks: 1 of 1 check runs are red or pending: PR size=PENDING"]
    );
}

#[test]
fn counts_a_pr_size_that_passed_on_a_waived_branch_like_any_run() {
    let fixture = ReadyCheck::new("rc-waived-green").with_checks(json!([check_run(
        "PR Size",
        "PR size",
        "COMPLETED",
        "SUCCESS"
    )]));
    fixture.waive("feature/issue-1\n");
    assert_eq!(
        fixture.rows("checks"),
        ["PASS checks: all 1 check runs are green"]
    );
}

#[test]
fn passes_an_unstable_pr_whose_only_red_check_is_the_waived_size() {
    let mut fixture = ReadyCheck::new("rc-unstable").with_checks(json!([failed_size()]));
    fixture.pr["mergeStateStatus"] = json!("UNSTABLE");
    fixture.waive("feature/issue-1\n");
    assert_eq!(fixture.rows("merge-state"), ["PASS merge-state: UNSTABLE"]);
}

#[test]
fn passes_an_unstable_pr_whose_only_red_run_a_rerun_replaced() {
    let mut fixture = ReadyCheck::new("rc-unstable-rerun")
        .with_checks(json!([run_at(0, "CANCELLED"), run_at(5, "SUCCESS")]));
    fixture.pr["mergeStateStatus"] = json!("UNSTABLE");
    assert_eq!(fixture.rows("merge-state"), ["PASS merge-state: UNSTABLE"]);
}

#[test]
fn passes_the_verdict_on_a_warning() {
    let mut fixture = ReadyCheck::new("rc-warn-verdict").with_checks(json!([failed_size()]));
    fixture.pr["mergeStateStatus"] = json!("UNSTABLE");
    fixture.waive("feature/issue-1\n");
    let out = fixture.check();
    assert_eq!(
        (out.code, out.stdout.lines().last()),
        (0, Some("VERDICT: PASS"))
    );
}

#[test]
fn fails_an_unstable_pr_on_a_branch_not_waived() {
    let mut fixture = ReadyCheck::new("rc-unstable-plain").with_checks(json!([failed_size()]));
    fixture.pr["mergeStateStatus"] = json!("UNSTABLE");
    assert_eq!(fixture.rows("merge-state"), ["FAIL merge-state: UNSTABLE"]);
}

#[test]
fn fails_an_unstable_pr_with_a_second_red_check() {
    let mut fixture = ReadyCheck::new("rc-unstable-two").with_checks(json!([
        failed_size(),
        check_run("CI", "test", "COMPLETED", "FAILURE"),
    ]));
    fixture.pr["mergeStateStatus"] = json!("UNSTABLE");
    fixture.waive("feature/issue-1\n");
    assert_eq!(fixture.rows("merge-state"), ["FAIL merge-state: UNSTABLE"]);
}

#[test]
fn fails_an_unstable_pr_with_a_status_that_is_not_success() {
    let mut fixture = ReadyCheck::new("rc-unstable-status").with_checks(json!([
        failed_size(),
        {"__typename": "StatusContext", "state": "PENDING"},
    ]));
    fixture.pr["mergeStateStatus"] = json!("UNSTABLE");
    fixture.waive("feature/issue-1\n");
    assert_eq!(fixture.rows("merge-state"), ["FAIL merge-state: UNSTABLE"]);
}

#[test]
fn fails_a_blocked_merge_state() {
    let mut fixture = ReadyCheck::new("rc-blocked");
    fixture.pr["mergeStateStatus"] = json!("BLOCKED");
    assert_eq!(fixture.rows("merge-state"), ["FAIL merge-state: BLOCKED"]);
}

#[test]
fn fails_a_draft_that_is_otherwise_ready_on_the_draft_check_alone() {
    let mut fixture = ReadyCheck::new("rc-draft-state");
    fixture.pr["isDraft"] = json!(true);
    fixture.pr["mergeStateStatus"] = json!("DRAFT");
    let out = fixture.check();
    let failed: Vec<&str> = out
        .stdout
        .lines()
        .filter(|line| line.starts_with("FAIL"))
        .collect();
    assert_eq!(failed, ["FAIL draft: still a draft"]);
}
