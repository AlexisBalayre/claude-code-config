mod common;

use common::{ReadyCheck, PR_HEAD};
use serde_json::{json, Value};

const OLD: &str = "0123456789abcdef0123456789abcdef01234567";
const PENDING: &str = "PENDING (retargeted; awaiting review)";

/// One reviewer's latest opinionated review, as `HEAD_STATE` lists it.
fn opinion(state: &str, kind: &str, login: &str, oid: &str) -> Value {
    json!({
        "state": state,
        "commit": {"oid": oid},
        "author": {"__typename": kind, "login": login},
    })
}

/// A PR whose head has a pending `claude-review` status and these reviews.
fn pending_with(test: &str, reviews: Value) -> ReadyCheck {
    let mut fixture = ReadyCheck::new(test).with_status("PENDING", "retargeted; awaiting review");
    fixture.state["data"]["repository"]["pullRequest"]["latestOpinionatedReviews"] =
        json!({"nodes": reviews});
    fixture
}

#[test]
fn asks_for_the_latest_opinionated_review_of_each_writer() {
    let fixture = ReadyCheck::new("rc-query-approvals");
    fixture.check();
    let calls = std::fs::read_to_string(fixture.tmp.path().join("gh/calls")).expect("the call log");
    assert!(
        calls.contains(
            "latestOpinionatedReviews(first:100,writersOnly:true){nodes{state commit{oid} author{__typename login}}}"
        ),
        "{calls}"
    );
}

#[test]
fn passes_a_pending_status_on_a_human_approval_of_the_head() {
    let fixture = pending_with(
        "rc-approved",
        json!([opinion("APPROVED", "User", "ada", PR_HEAD)]),
    );
    assert_eq!(
        fixture.rows("claude-review"),
        [format!(
            "PASS claude-review: {PENDING}; passed by a human approval of the head from ada"
        )]
    );
}

#[test]
fn passes_a_head_with_no_status_on_a_human_approval_of_it() {
    let mut fixture = pending_with(
        "rc-approved-absent",
        json!([opinion("APPROVED", "User", "ada", PR_HEAD)]),
    );
    fixture.state["data"]["repository"]["object"] = Value::Null;
    assert_eq!(
        fixture.rows("claude-review"),
        ["PASS claude-review: no status on the head; passed by a human approval of the head from ada"]
    );
}

#[test]
fn passes_on_a_current_approval_listed_after_ones_that_do_not_count() {
    let fixture = pending_with(
        "rc-approved-mixed",
        json!([
            opinion("APPROVED", "Bot", "robot", PR_HEAD),
            opinion("APPROVED", "User", "bob", OLD),
            opinion("APPROVED", "User", "ada", PR_HEAD),
        ]),
    );
    assert_eq!(
        fixture.rows("claude-review"),
        [format!(
            "PASS claude-review: {PENDING}; passed by a human approval of the head from ada"
        )]
    );
}

#[test]
fn fails_an_approval_of_an_earlier_commit() {
    let fixture = pending_with(
        "rc-approved-old",
        json!([opinion("APPROVED", "User", "ada", OLD)]),
    );
    assert_eq!(
        fixture.rows("claude-review"),
        [format!(
            "FAIL claude-review: {PENDING}; ada approved 0123456, not the head abcdef1"
        )]
    );
}

#[test]
fn fails_an_approval_by_a_bot() {
    let fixture = pending_with(
        "rc-approved-bot",
        json!([opinion("APPROVED", "Bot", "robot", PR_HEAD)]),
    );
    assert_eq!(
        fixture.rows("claude-review"),
        [format!(
            "FAIL claude-review: {PENDING}; the approval by robot is not a human's"
        )]
    );
}

#[test]
fn counts_no_review_of_the_head_that_requests_changes() {
    let fixture = pending_with(
        "rc-changes",
        json!([opinion("CHANGES_REQUESTED", "User", "ada", PR_HEAD)]),
    );
    assert_eq!(
        fixture.rows("claude-review"),
        [format!("FAIL claude-review: {PENDING}")]
    );
}
