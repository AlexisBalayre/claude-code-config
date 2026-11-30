mod common;

use common::{with_checks, ReadyCheck};
use serde_json::{json, Value};

const PENDING: &str = "PENDING (retargeted; awaiting review)";
const BY_ADA: &str = "; passed by a human approval, the /approve comment of ada on the head";

/// One PR comment, as `HEAD_STATE` lists it.
fn comment(body: &str, kind: &str, association: &str, login: &str) -> Value {
    json!({
        "body": body,
        "authorAssociation": association,
        "author": {"__typename": kind, "login": login},
    })
}

/// The owner's approval of the head.
fn approval() -> Value {
    comment("/approve abcdef1", "User", "OWNER", "ada")
}

/// A PR with no bot review, a pending `claude-review` status on its head and these comments.
fn pending_with(test: &str, comments: Value) -> ReadyCheck {
    let mut fixture = ReadyCheck::new(test).with_status("PENDING", "retargeted; awaiting review");
    fixture.pr["reviews"] = json!([]);
    fixture.state["data"]["repository"]["pullRequest"]["comments"] = json!({"nodes": comments});
    fixture
}

fn assert_refused(fixture: ReadyCheck, reason: &str) {
    assert_eq!(
        fixture.rows("claude-review"),
        [format!("FAIL claude-review: {PENDING}; {reason}")]
    );
    assert_eq!(
        fixture.rows("review"),
        ["FAIL review: the review bot has posted no review"]
    );
    assert_eq!(
        fixture.rows("importants"),
        ["FAIL importants: no verdict on the head: retargeted; awaiting review"]
    );
}

#[test]
fn asks_for_the_newest_hundred_comments_and_who_wrote_them() {
    let fixture = ReadyCheck::new("rc-query-comments");
    fixture.check();
    let calls = std::fs::read_to_string(fixture.tmp.path().join("gh/calls")).expect("the call log");
    assert!(
        calls
            .contains("comments(last:100){nodes{body authorAssociation author{__typename login}}}"),
        "{calls}"
    );
}

#[test]
fn passes_the_three_verdict_rows_on_an_approval_of_the_head_and_says_so() {
    let fixture = pending_with("rc-approved", json!([approval()]));
    assert_eq!(
        fixture.rows("claude-review"),
        [format!("PASS claude-review: {PENDING}{BY_ADA}")]
    );
    assert_eq!(
        fixture.rows("review"),
        [format!(
            "PASS review: the review bot has posted no review{BY_ADA}"
        )]
    );
    assert_eq!(
        fixture.rows("importants"),
        [format!(
            "PASS importants: no verdict on the head: retargeted; awaiting review{BY_ADA}"
        )]
    );
}

#[test]
fn passes_an_unstable_pr_whose_only_red_status_the_approval_stands_in_for() {
    let mut fixture = pending_with("rc-approved-unstable", json!([approval()]));
    fixture.state = with_checks(
        fixture.state,
        json!([{"__typename": "StatusContext", "context": "claude-review", "state": "PENDING"}]),
    );
    fixture.pr["mergeStateStatus"] = json!("UNSTABLE");
    let out = fixture.check();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn fails_an_approved_unstable_pr_with_another_red_status() {
    let mut fixture = pending_with("rc-approved-other-status", json!([approval()]));
    fixture.state = with_checks(
        fixture.state,
        json!([{"__typename": "StatusContext", "context": "other", "state": "PENDING"}]),
    );
    fixture.pr["mergeStateStatus"] = json!("UNSTABLE");
    assert_eq!(fixture.rows("merge-state"), ["FAIL merge-state: UNSTABLE"]);
}

#[test]
fn passes_a_head_with_no_status_on_an_approval_of_it() {
    let mut fixture = pending_with("rc-approved-absent", json!([approval()]));
    fixture.state["data"]["repository"]["object"] = Value::Null;
    assert_eq!(
        fixture.rows("claude-review"),
        [format!("PASS claude-review: no status on the head{BY_ADA}")]
    );
}

#[test]
fn takes_an_approval_from_a_member_or_collaborator_with_space_around_it() {
    for association in ["MEMBER", "COLLABORATOR"] {
        let body = "/approve abcdef1\r\n";
        let fixture = pending_with(
            "rc-approved-roles",
            json!([comment(body, "User", association, "ada")]),
        );
        assert_eq!(
            fixture.rows("claude-review"),
            [format!("PASS claude-review: {PENDING}{BY_ADA}")]
        );
    }
}

#[test]
fn fails_an_approval_of_an_earlier_commit() {
    let old = comment("/approve 0123456", "User", "OWNER", "ada");
    assert_refused(
        pending_with("rc-approved-old", json!([old])),
        "ada approved 0123456, not the head abcdef1",
    );
}

#[test]
fn fails_an_approval_by_a_bot() {
    let bot = comment("/approve abcdef1", "Bot", "COLLABORATOR", "robot");
    assert_refused(
        pending_with("rc-approved-bot", json!([bot])),
        "the /approve by robot is not a human's",
    );
}

#[test]
fn fails_an_approval_by_an_outsider() {
    let outsider = comment("/approve abcdef1", "User", "CONTRIBUTOR", "eve");
    assert_refused(
        pending_with("rc-approved-outsider", json!([outsider])),
        "eve is no owner, member or collaborator (CONTRIBUTOR)",
    );
}

#[test]
fn reads_no_approval_from_a_comment_that_says_more_than_the_command() {
    for body in [
        "/approve",
        "/approve abcdef12",
        "Comment /approve abcdef1",
        "/approve abcdef1 once CI is green",
    ] {
        let fixture = pending_with(
            "rc-approved-prose",
            json!([comment(body, "User", "OWNER", "ada")]),
        );
        assert_eq!(
            fixture.rows("claude-review"),
            [format!("FAIL claude-review: {PENDING}")],
            "{body}"
        );
    }
}

#[test]
fn keeps_failing_the_importants_a_green_status_counts_despite_an_approval() {
    let mut fixture =
        ReadyCheck::new("rc-approved-importants").with_status("SUCCESS", "2 important finding(s)");
    fixture.state["data"]["repository"]["pullRequest"]["comments"] = json!({"nodes": [approval()]});
    assert_eq!(
        fixture.rows("importants"),
        ["FAIL importants: 2 blocking important finding(s) in the head's verdict"]
    );
}
