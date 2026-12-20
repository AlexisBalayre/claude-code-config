mod common;

use common::{head_state, hook, path_with, review, run, ReadyCheck, PR_HEAD};
use serde_json::{json, Value};

const OLD: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn passes_a_reviewed_green_mergeable_pr() {
    let out = ReadyCheck::new("rc-pass").check();
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (
            0,
            "INFO pr: #1 OPEN abcdef1 feature/issue-1 feat: a change\n\
             PASS draft: marked ready for review\n\
             PASS checks: all 0 check runs are green\n\
             PASS claude-review: SUCCESS (no blocking issues)\n\
             PASS review: reviewed at 2026-10-29T10:00:00Z, on the head commit\n\
             PASS importants: no blocking important in the head's verdict\n\
             PASS threads: 0 of 0 threads unresolved\n\
             PASS merge-state: CLEAN\n\
             PASS body: the four headings, the closing line and the Proof line are there, with no \"Generated with\" footer\n\
             PASS dashes: no U+2014 or U+2013 in the title or body\n\
             VERDICT: PASS\n"
        ),
        "{}",
        out.stderr
    );
}

#[test]
fn reads_github_in_two_calls() {
    let fixture = ReadyCheck::new("rc-calls");
    fixture.check();
    let calls = std::fs::read_to_string(fixture.tmp.path().join("gh/calls")).expect("the call log");
    let calls: Vec<&str> = calls.lines().collect();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(
        calls[0],
        "pr view 1 --json number,state,isDraft,headRefName,headRefOid,mergeStateStatus,reviews,title,body,isCrossRepository"
    );
    assert!(
        calls[1].starts_with(&format!(
            "api graphql -F owner={{owner}} -F name={{repo}} -F n=1 -f oid={PR_HEAD} -f query="
        )),
        "{}",
        calls[1]
    );
}

#[test]
fn asks_for_the_claude_review_status_of_the_head() {
    let fixture = ReadyCheck::new("rc-query-status");
    fixture.check();
    let calls = std::fs::read_to_string(fixture.tmp.path().join("gh/calls")).expect("the call log");
    assert!(
        calls.contains("object(oid:$oid){... on Commit{status{context(name:\"claude-review\"){state description targetUrl}}"),
        "{calls}"
    );
}

#[test]
fn asks_for_a_hundred_checks_of_the_head_their_total_and_the_event_of_each_run() {
    let fixture = ReadyCheck::new("rc-query-checks");
    fixture.check();
    let calls = std::fs::read_to_string(fixture.tmp.path().join("gh/calls")).expect("the call log");
    assert!(
        calls.contains(
            "statusCheckRollup{contexts(first:100){totalCount nodes{__typename ... on CheckRun{name status conclusion startedAt completedAt checkSuite{workflowRun{event workflow{name}}}} ... on StatusContext{context state}}}}"
        ),
        "{calls}"
    );
}

#[test]
fn asks_for_a_hundred_threads_and_their_total() {
    let fixture = ReadyCheck::new("rc-query-threads");
    fixture.check();
    let calls = std::fs::read_to_string(fixture.tmp.path().join("gh/calls")).expect("the call log");
    assert!(
        calls.contains(
            "pullRequest(number:$n){reviewThreads(first:100){totalCount nodes{isResolved}} "
        ),
        "{calls}"
    );
}

#[test]
fn takes_the_pr_number_with_a_hash() {
    let out = ReadyCheck::new("rc-hash").check_args(&["#1"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn exits_2_without_a_pr_number() {
    for args in [&[][..], &["one"], &["1", "2"]] {
        let out = ReadyCheck::new("rc-usage").check_args(args);
        assert_eq!(out.code, 2, "args {args:?}");
        assert!(out.stderr.contains("usage:"), "{}", out.stderr);
    }
}

#[test]
fn exits_2_when_gh_cannot_read_the_pr() {
    let out = ReadyCheck::new("rc-no-pr").check_args(&["7"]);
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("gh pr view failed"), "{}", out.stderr);
    assert_eq!(out.stdout, "");
}

#[test]
fn exits_2_when_the_reply_lists_no_review_threads() {
    let mut fixture = ReadyCheck::new("rc-no-threads");
    fixture.state = json!({"data": {"repository": {"pullRequest": null}}});
    let out = fixture.check();
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("no review threads"), "{}", out.stderr);
}

#[test]
fn fails_a_draft() {
    let mut fixture = ReadyCheck::new("rc-draft");
    fixture.pr["isDraft"] = json!(true);
    assert_eq!(fixture.rows("draft"), ["FAIL draft: still a draft"]);
}

#[test]
fn exits_1_with_a_failing_verdict_when_a_check_fails() {
    let mut fixture = ReadyCheck::new("rc-verdict");
    fixture.pr["isDraft"] = json!(true);
    let out = fixture.check();
    assert_eq!(
        (out.code, out.stdout.lines().last()),
        (1, Some("VERDICT: FAIL"))
    );
}

#[test]
fn fails_a_pending_claude_review_status() {
    let fixture =
        ReadyCheck::new("rc-status-pending").with_status("PENDING", "retargeted; awaiting review");
    assert_eq!(
        fixture.rows("claude-review"),
        ["FAIL claude-review: PENDING (retargeted; awaiting review)"]
    );
}

#[test]
fn fails_a_head_with_no_claude_review_status() {
    let mut fixture = ReadyCheck::new("rc-status-absent");
    fixture.state["data"]["repository"]["object"] = Value::Null;
    assert_eq!(
        fixture.rows("claude-review"),
        ["FAIL claude-review: no status on the head"]
    );
}

#[test]
fn counts_no_verdict_for_a_head_with_no_status() {
    let mut fixture = ReadyCheck::new("rc-status-absent-verdict");
    fixture.state["data"]["repository"]["object"] = Value::Null;
    assert_eq!(
        fixture.rows("importants"),
        ["FAIL importants: no verdict on the head"]
    );
}

#[test]
fn fails_with_no_review() {
    let mut fixture = ReadyCheck::new("rc-no-review");
    fixture.pr["reviews"] = json!([]);
    assert_eq!(
        fixture.rows("review"),
        ["FAIL review: the review bot has posted no review"]
    );
}

#[test]
fn fails_a_review_that_is_not_on_the_head() {
    let mut fixture = ReadyCheck::new("rc-stale");
    fixture.pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    assert_eq!(
        fixture.rows("review"),
        ["FAIL review: last reviewed on 0123456, but the head is abcdef1"]
    );
}

#[test]
fn passes_the_review_of_a_head_whose_verdict_ci_kept() {
    // The line the preflight's own test writes, so the two sides cannot drift apart.
    let written = include_str!("../../review/test/fixtures/kept-verdict.txt").trim();
    let mut fixture = ReadyCheck::new("rc-kept-review").with_status("SUCCESS", written);
    fixture.pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    assert_eq!(
        fixture.rows("review"),
        ["PASS review: verdict kept by CI; last round 2026-10-29T10:00:00Z on 0123456"]
    );
    let mut plain = ReadyCheck::new("rc-kept-no-review")
        .with_status("SUCCESS", "Verdict kept from 0123456; no blocking issues");
    plain.pr["reviews"] = json!([]);
    assert_eq!(
        plain.rows("review"),
        ["FAIL review: the review bot has posted no review"]
    );
}

#[test]
fn keeps_no_verdict_from_a_status_that_is_not_a_success() {
    let mut fixture = ReadyCheck::new("rc-kept-pending")
        .with_status("PENDING", "Verdict kept from 0123456; no blocking issues");
    fixture.pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    assert_eq!(
        fixture.rows("review"),
        [format!(
            "FAIL review: last reviewed on 0123456, but the head is abcdef1; to pass on your own verdict, comment: /approve {PR_HEAD}"
        )]
    );
}

#[test]
fn fails_a_kept_verdict_that_names_an_older_round() {
    let newer = "fedcba9876543210fedcba9876543210fedcba98";
    let mut fixture = ReadyCheck::new("rc-kept-older")
        .with_status("SUCCESS", "Verdict kept from 0123456; no blocking issues");
    fixture.pr["reviews"] = json!([
        review("2026-10-29T10:00:00Z", OLD),
        review("2026-10-29T11:00:00Z", newer),
    ]);
    assert_eq!(
        fixture.rows("review"),
        ["FAIL review: the status keeps the verdict of 0123456, but the last round is on fedcba9; comment @claude review"]
    );
}

#[test]
fn judges_the_review_submitted_last_not_the_one_listed_last() {
    let mut fixture = ReadyCheck::new("rc-newest");
    fixture.pr["reviews"] = json!([
        review("2026-10-29T11:00:00Z", OLD),
        review("2026-10-29T10:00:00Z", PR_HEAD),
    ]);
    assert_eq!(
        fixture.rows("review"),
        ["FAIL review: last reviewed on 0123456, but the head is abcdef1"]
    );
}

#[test]
fn ignores_a_review_by_another_author() {
    let mut fixture = ReadyCheck::new("rc-author");
    fixture.pr["reviews"][0]["author"]["login"] = json!("someone");
    assert_eq!(
        fixture.rows("review"),
        ["FAIL review: the review bot has posted no review"]
    );
}

#[test]
fn ignores_a_bot_review_without_the_review_heading() {
    let mut fixture = ReadyCheck::new("rc-heading");
    let mut inline_comment = review("2026-10-29T11:00:00Z", OLD);
    inline_comment["body"] = json!("");
    fixture.pr["reviews"]
        .as_array_mut()
        .expect("reviews")
        .push(inline_comment);
    assert_eq!(
        fixture.rows("review"),
        ["PASS review: reviewed at 2026-10-29T10:00:00Z, on the head commit"]
    );
}

#[test]
fn reads_no_verdict_from_a_status_that_is_not_a_success() {
    let fixture = ReadyCheck::new("rc-stale-verdict").with_status("PENDING", "no blocking issues");
    assert_eq!(
        fixture.rows("importants"),
        ["FAIL importants: no verdict on the head: no blocking issues"]
    );
}

#[test]
fn fails_on_the_importants_a_successful_status_counts() {
    let fixture = ReadyCheck::new("rc-importants").with_status("SUCCESS", "2 important finding(s)");
    assert_eq!(
        fixture.rows("importants"),
        ["FAIL importants: 2 blocking important finding(s) in the head's verdict"]
    );
}

#[test]
fn reads_the_count_after_the_last_semicolon_of_a_kept_verdict() {
    let kept = ReadyCheck::new("rc-kept-open").with_status(
        "SUCCESS",
        "Verdict kept from abc1234; 2 important finding(s)",
    );
    assert_eq!(
        kept.rows("importants"),
        ["FAIL importants: 2 blocking important finding(s) in the head's verdict"]
    );
    let clean = ReadyCheck::new("rc-kept-clean")
        .with_status("SUCCESS", "Verdict kept from abc1234; no blocking issues");
    assert_eq!(
        clean.rows("importants"),
        ["PASS importants: no blocking important in the head's verdict"]
    );
    let unreadable = ReadyCheck::new("rc-kept-unreadable")
        .with_status("SUCCESS", "Verdict kept from abc1234; no count");
    assert_eq!(
        unreadable.rows("importants"),
        ["FAIL importants: the status counts no importants: Verdict kept from abc1234; no count"]
    );
}

#[test]
fn passes_the_status_check_on_a_success_that_counts_importants() {
    let fixture =
        ReadyCheck::new("rc-status-importants").with_status("SUCCESS", "2 important finding(s)");
    assert_eq!(
        fixture.rows("claude-review"),
        ["PASS claude-review: SUCCESS (2 important finding(s))"]
    );
}

#[test]
fn fails_on_the_status_count_when_a_later_partial_pass_found_nothing() {
    let mut fixture =
        ReadyCheck::new("rc-partial").with_status("SUCCESS", "1 important finding(s)");
    fixture.pr["reviews"] = json!([
        review("2026-10-29T10:00:00Z", PR_HEAD),
        review("2026-10-29T11:00:00Z", PR_HEAD)
    ]);
    fixture.pr["reviews"][0]["body"] =
        json!("## Claude code review\n\n1 important finding on the diff below.");
    assert_eq!(
        fixture.rows("importants"),
        ["FAIL importants: 1 blocking important finding(s) in the head's verdict"]
    );
}

#[test]
fn counts_no_important_a_review_body_only_quotes() {
    let mut fixture = ReadyCheck::new("rc-quoted");
    fixture.pr["reviews"][0]["body"] = json!(
        "## Claude code review\n\nNo blocking issues found.\n\n- `a.sh:1` (docs): prints\n\n1 important finding on the diff below."
    );
    assert_eq!(
        fixture.rows("importants"),
        ["PASS importants: no blocking important in the head's verdict"]
    );
}

#[test]
fn fails_a_head_with_only_not_reviewed_passes() {
    let fixture = ReadyCheck::new("rc-not-reviewed")
        .with_status("FAILURE", "Not reviewed: no reviewer was spawned; re-run");
    assert_eq!(
        fixture.rows("importants"),
        ["FAIL importants: no verdict on the head: Not reviewed: no reviewer was spawned; re-run"]
    );
}

/// A PR the review left as small, unreviewed, with the default branch's profile serving `profile`.
fn small_pr(test: &str, description: &str, profile: Option<&str>) -> ReadyCheck {
    let mut fixture = ReadyCheck::new(test).with_status("PENDING", description);
    *link(&mut fixture) = json!("https://github.com/o/r/actions/runs/1?pr=1");
    fixture.pr["reviews"] = json!([]);
    fixture.pr["mergeStateStatus"] = json!("UNSTABLE");
    fixture = fixture.with_checks(json!([
        {"__typename": "StatusContext", "context": "claude-review", "state": "PENDING"}
    ]));
    if let Some(profile) = profile {
        let served = fixture.tmp.path().join("gh/profile.json");
        std::fs::write(served, json!({"text": profile}).to_string()).expect("the profile");
    }
    fixture
}

const SMALL: &str = "Not reviewed (small): 2 changed lines";
const SET: Option<&str> = Some("REVIEW_SMALL_PR_LINES=10 # a comment\n");

/// The link of the head's `claude-review` status.
fn link(fixture: &mut ReadyCheck) -> &mut Value {
    &mut fixture.state["data"]["repository"]["object"]["status"]["context"]["targetUrl"]
}

#[test]
fn passes_no_small_status_posted_for_another_pr() {
    for (case, target) in [
        json!(null),
        json!("https://github.com/o/r/actions/runs/1"),
        json!("https://github.com/o/r/actions/runs/1?pr=11"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut fixture = small_pr(&format!("rc-small-link-{case}"), SMALL, SET);
        *link(&mut fixture) = target.clone();
        let rows = fixture.rows("claude-review");
        assert!(rows[0].starts_with("FAIL "), "{target}: {rows:?}");
    }
}

#[test]
fn passes_no_small_description_on_a_status_that_is_not_pending() {
    let mut fixture = small_pr("rc-small-failed", SMALL, SET);
    fixture.state["data"]["repository"]["object"]["status"]["context"]["state"] = json!("FAILURE");
    let rows = fixture.rows("claude-review");
    assert!(rows[0].starts_with("FAIL "), "{rows:?}");
}

#[test]
fn takes_no_small_pr_key_from_the_environment() {
    let fixture = small_pr("rc-small-env", SMALL, Some("GIT_TRUNK=main\n"));
    fixture.check(); // writes the gh fixtures
    let mut command = hook("ready-check");
    command
        .arg("1")
        .current_dir(fixture.tmp.path().join("repo"))
        .env("PATH", path_with(&[&fixture.tmp.path().join("bin")]))
        .env("REVIEW_SMALL_PR_LINES", "10");
    let out = run(&mut command, "");
    assert!(out.stdout.contains("FAIL claude-review:"), "{}", out.text());
}

#[test]
fn passes_no_small_status_on_a_pr_with_a_review_round() {
    let mut fixture = small_pr("rc-small-reviewed", SMALL, SET);
    fixture.pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    for check in ["claude-review", "review", "importants", "merge-state"] {
        let rows = fixture.rows(check);
        assert!(rows[0].starts_with("FAIL "), "{rows:?}");
    }
}

#[test]
fn passes_a_small_pr_when_the_default_branch_sets_the_key() {
    let fixture = small_pr(
        "rc-small",
        SMALL,
        Some("export REVIEW_SMALL_PR_LINES=\"10\" # small PRs\n"),
    );
    let out = fixture.check();
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        out.stdout.contains(
            "PASS claude-review: PENDING (Not reviewed (small): 2 changed lines); passed as a small PR"
        ),
        "{}",
        out.stdout
    );
}

#[test]
fn fails_a_small_pr_without_the_key() {
    let cases = [
        None,
        Some("GIT_TRUNK=main\n"),
        Some("REVIEW_SMALL_PR_LINES=0\n"),
        Some("REVIEW_SMALL_PR_LINES=\"\"\n"),
    ];
    for (case, profile) in cases.into_iter().enumerate() {
        let fixture = small_pr(&format!("rc-small-off-{case}"), SMALL, profile);
        // The PR's own tree sets it, which must not count.
        let own = fixture.tmp.path().join("repo/.claude");
        std::fs::create_dir_all(&own).expect("the tree's profile folder");
        std::fs::write(own.join("project.env"), "REVIEW_SMALL_PR_LINES=10\n").expect("the profile");
        for check in ["claude-review", "review", "importants", "merge-state"] {
            let rows = fixture.rows(check);
            assert!(rows[0].starts_with("FAIL "), "{profile:?}: {rows:?}");
        }
    }
}

#[test]
fn passes_no_other_pending_status_with_the_key() {
    for (case, description) in [
        "Not reviewed: this PR used its 5 review rounds; comment @claude review to run another",
        "base changed from main; comment @claude review full",
    ]
    .into_iter()
    .enumerate()
    {
        let test = format!("rc-small-other-{case}");
        let fixture = small_pr(&test, description, Some("REVIEW_SMALL_PR_LINES=10\n"));
        let rows = fixture.rows("claude-review");
        assert!(rows[0].starts_with("FAIL "), "{rows:?}");
    }
}

#[test]
fn still_fails_an_unresolved_thread_on_a_small_pr() {
    let mut fixture = small_pr("rc-small-thread", SMALL, Some("REVIEW_SMALL_PR_LINES=10\n"));
    fixture.state["data"]["repository"]["pullRequest"]["reviewThreads"] =
        json!({"totalCount": 1, "nodes": [{"isResolved": false}]});
    assert_eq!(
        fixture.rows("threads"),
        ["FAIL threads: 1 of 1 threads unresolved"]
    );
}

#[test]
fn fails_a_successful_status_whose_description_counts_nothing() {
    let fixture = ReadyCheck::new("rc-wording").with_status("SUCCESS", "all good");
    assert_eq!(
        fixture.rows("importants"),
        ["FAIL importants: the status counts no importants: all good"]
    );
}

#[test]
fn fails_an_unresolved_thread() {
    let mut fixture = ReadyCheck::new("rc-threads");
    fixture.state = head_state("SUCCESS", "no blocking issues", &[true, false, true]);
    assert_eq!(
        fixture.rows("threads"),
        ["FAIL threads: 1 of 3 threads unresolved"]
    );
}

#[test]
fn passes_resolved_threads() {
    let mut fixture = ReadyCheck::new("rc-resolved");
    fixture.state = head_state("SUCCESS", "no blocking issues", &[true, true]);
    assert_eq!(
        fixture.rows("threads"),
        ["PASS threads: 0 of 2 threads unresolved"]
    );
}

#[test]
fn fails_a_pr_with_more_threads_than_the_page_read() {
    let mut fixture = ReadyCheck::new("rc-page");
    fixture.state = head_state("SUCCESS", "no blocking issues", &[true]);
    fixture.state["data"]["repository"]["pullRequest"]["reviewThreads"]["totalCount"] = json!(130);
    assert_eq!(
        fixture.rows("threads"),
        ["FAIL threads: only 1 of 130 threads were read"]
    );
}

#[test]
fn fails_a_body_missing_a_heading() {
    for heading in ["## Goal", "## What changed", "## Done", "## Merge danger"] {
        let mut fixture = ReadyCheck::new("rc-heading-missing");
        let body = fixture.pr["body"]
            .as_str()
            .expect("a body")
            .replace(heading, "## Other");
        fixture.pr["body"] = json!(body);
        assert_eq!(
            fixture.rows("body"),
            [format!("FAIL body: no {heading} heading")]
        );
    }
}

#[test]
fn fails_a_heading_that_only_appears_inside_a_line() {
    let mut fixture = ReadyCheck::new("rc-heading-inline");
    let body = fixture.pr["body"]
        .as_str()
        .expect("a body")
        .replace("## Done", "See ## Done");
    fixture.pr["body"] = json!(body);
    assert_eq!(fixture.rows("body"), ["FAIL body: no ## Done heading"]);
}

/// Return the body row of a PR whose Proof line and the line before it are `lines`.
fn body_row_with_proof(test: &str, lines: &str) -> Vec<String> {
    let mut fixture = ReadyCheck::new(test);
    let body = fixture.pr["body"].as_str().expect("a body");
    fixture.pr["body"] = json!(body.replace("\nProof: test: it_works", lines));
    fixture.rows("body")
}

const NO_PROOF: &str =
    "FAIL body: no \"Proof: <test|check|removal>: <evidence>\" line after a blank line";

#[test]
fn takes_each_of_the_three_proof_forms() {
    for form in ["test", "check", "removal"] {
        let rows = body_row_with_proof("rc-proof-forms", &format!("\nProof: {form}: evidence"));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with("PASS body:"), "{form}: {rows:?}");
    }
}

#[test]
fn fails_a_body_with_no_proof_line() {
    assert_eq!(body_row_with_proof("rc-proof-none", ""), [NO_PROOF]);
}

#[test]
fn fails_a_proof_line_glued_under_a_done_item() {
    let mut fixture = ReadyCheck::new("rc-proof-glued");
    let body = fixture.pr["body"].as_str().expect("a body");
    fixture.pr["body"] = json!(body.replace("\n\nProof:", "\nProof:"));
    assert_eq!(fixture.rows("body"), [NO_PROOF]);
}

#[test]
fn fails_a_proof_line_of_another_form() {
    let rows = body_row_with_proof("rc-proof-form", "\nProof: manual: clicked through");
    assert_eq!(rows, [NO_PROOF]);
}

#[test]
fn fails_a_proof_line_with_no_evidence() {
    assert_eq!(
        body_row_with_proof("rc-proof-empty", "\nProof: test:   "),
        [NO_PROOF]
    );
}

#[test]
fn fails_a_proof_line_that_starts_mid_line() {
    let rows = body_row_with_proof("rc-proof-mid", "\nSee Proof: test: x in the thread");
    assert_eq!(rows, [NO_PROOF]);
}

#[test]
fn fails_a_body_with_a_generated_with_footer() {
    let rows = body_row_with_proof("rc-footer", "\nProof: test: x\n\nGenerated with a tool\n");
    assert_eq!(rows, ["FAIL body: a \"Generated with\" footer"]);
}

#[test]
fn fails_a_footer_that_opens_with_an_emoji_and_ends_on_a_session_link() {
    let rows = body_row_with_proof(
        "rc-footer-emoji",
        "\nProof: test: x\n\n\u{1F916} Generated with [a tool](https://example.com)\n\nhttps://example.com/session\n",
    );
    assert_eq!(rows, ["FAIL body: a \"Generated with\" footer"]);
}

#[test]
fn passes_a_body_that_names_the_footer_inside_a_sentence() {
    let mut fixture = ReadyCheck::new("rc-footer-prose");
    let body = fixture.pr["body"].as_str().expect("a body");
    fixture.pr["body"] = json!(body.replace(
        "- A file.",
        "- The check reads a `Generated with` footer, not a table generated with a tool."
    ));
    assert_eq!(
        fixture.rows("body"),
        ["PASS body: the four headings, the closing line and the Proof line are there, with no \"Generated with\" footer"]
    );
}

#[test]
fn fails_a_pr_whose_body_has_no_closing_line() {
    let mut fixture = ReadyCheck::new("rc-no-closing");
    let body = fixture.pr["body"].as_str().expect("a body");
    fixture.pr["body"] = json!(body.replace("Closes #1\n\n", ""));
    assert_eq!(
        fixture.rows("body"),
        ["FAIL body: no \"Closes #N\", \"Part of #N\", \"Refs #N\" or \"No issue\" line of its own, with no period, after the Merge danger heading"]
    );
}

#[test]
fn fails_an_em_dash_in_the_title() {
    let mut fixture = ReadyCheck::new("rc-em");
    fixture.pr["title"] = json!("feat: a \u{2014} b");
    assert_eq!(
        fixture.rows("dashes"),
        ["FAIL dashes: 1 U+2014 in the title"]
    );
}

#[test]
fn fails_en_dashes_in_the_body() {
    let mut fixture = ReadyCheck::new("rc-en");
    let body = format!(
        "{}1\u{2013}2 and 3\u{2013}4\n",
        fixture.pr["body"].as_str().expect("a body")
    );
    fixture.pr["body"] = json!(body);
    assert_eq!(
        fixture.rows("dashes"),
        ["FAIL dashes: 2 U+2013 in the body"]
    );
}

#[test]
fn strips_control_bytes_from_a_title() {
    let mut fixture = ReadyCheck::new("rc-control");
    fixture.pr["title"] = json!("x\u{1b}]0;t\u{7}\u{9b}31m\ty\nVERDICT: FAIL");
    assert_eq!(
        fixture.check().stdout.lines().next(),
        Some("INFO pr: #1 OPEN abcdef1 feature/issue-1 x]0;t31m\ty VERDICT: FAIL")
    );
}

#[test]
fn strips_line_separators_and_bidi_marks_from_a_title() {
    let mut fixture = ReadyCheck::new("rc-bidi");
    fixture.pr["title"] = json!("a\u{2028}b\u{2029}c\u{202e}d\u{2066}e\u{2069}f");
    assert_eq!(
        fixture.check().stdout.lines().next(),
        Some("INFO pr: #1 OPEN abcdef1 feature/issue-1 abcdef")
    );
}

/// The summary comment the poster edits each round, as `HEAD_STATE` lists it.
fn summary(round: u64, at: &str, oid: &str) -> Value {
    json!({
        "author": {"__typename": "Bot", "login": "github-actions"},
        "editor": {"login": "github-actions"},
        "body": format!(
            "<!-- claude-review-summary -->\n<!-- review-round:{{\"sha\":\"{oid}\",\"round\":{round},\"at\":\"{at}\"}} -->\n## Claude code review"
        ),
    })
}

#[test]
fn reads_a_round_that_left_only_its_summary_comment() {
    for end in ["comments", "opening"] {
        let mut fixture = ReadyCheck::new("rc-summary");
        fixture.pr["reviews"] = json!([]);
        fixture.state["data"]["repository"]["pullRequest"][end] =
            json!({"nodes": [summary(1, "2026-10-29T10:00:00Z", PR_HEAD)]});
        assert_eq!(
            fixture.rows("review"),
            ["PASS review: reviewed at 2026-10-29T10:00:00Z, on the head commit"],
            "{end}"
        );
    }
}

// The poster's own tests hold its output to the same file.
#[test]
fn reads_the_record_the_poster_writes() {
    let mut written = summary(1, "2026-10-29T10:00:00Z", PR_HEAD);
    written["body"] = json!(include_str!(
        "../../review/test/fixtures/summary-comment.txt"
    ));
    let mut fixture = ReadyCheck::new("rc-summary-written");
    fixture.pr["reviews"] = json!([]);
    fixture.state["data"]["repository"]["pullRequest"]["comments"] = json!({"nodes": [written]});
    assert_eq!(
        fixture.rows("review"),
        ["PASS review: reviewed at 2026-10-29T10:00:00Z, on the head commit"]
    );
}

// The canned reply holds these fields whatever the query asks for.
#[test]
fn asks_both_ends_of_the_comments_for_their_last_editor() {
    let fixture = ReadyCheck::new("rc-summary-query");
    fixture.rows("review");
    let calls = std::fs::read_to_string(fixture.tmp.path().join("gh/calls")).expect("the calls");
    for asked in [
        "comments(last:100){nodes{body authorAssociation author{__typename login} editor{login}}}",
        "opening:comments(first:100){nodes{body author{__typename login} editor{login}}}",
    ] {
        assert!(calls.contains(asked), "{calls}");
    }
}

#[test]
fn takes_the_later_of_the_summary_record_and_a_headed_review() {
    let mut fixture = ReadyCheck::new("rc-summary-newest");
    fixture.pr["reviews"] = json!([review("2026-10-29T11:00:00Z", OLD)]);
    fixture.state["data"]["repository"]["pullRequest"]["comments"] =
        json!({"nodes": [summary(1, "2026-10-29T10:00:00Z", PR_HEAD)]});
    assert_eq!(
        fixture.rows("review"),
        ["FAIL review: last reviewed on 0123456, but the head is abcdef1"]
    );
}

#[test]
fn ignores_a_summary_record_the_poster_did_not_write_or_last_edit() {
    let real = summary(1, "2026-10-29T10:00:00Z", PR_HEAD);
    let mut by_user = real.clone();
    by_user["author"] = json!({"__typename": "User", "login": "github-actions"});
    let mut by_other_bot = real.clone();
    by_other_bot["author"]["login"] = json!("dependabot");
    let mut edited = real.clone();
    edited["editor"] = json!({"login": "someone"});
    let mut unmarked = real.clone();
    unmarked["body"] = json!(format!("quoted:\n{}", real["body"].as_str().unwrap()));
    let mut other_marker = real.clone();
    other_marker["body"] = json!(real["body"]
        .as_str()
        .unwrap()
        .replace("claude-review-summary", "another-comment"));
    for comment in [by_user, by_other_bot, edited, unmarked, other_marker] {
        let mut fixture = ReadyCheck::new("rc-summary-forged");
        fixture.pr["reviews"] = json!([]);
        fixture.state["data"]["repository"]["pullRequest"]["comments"] =
            json!({"nodes": [comment]});
        assert_eq!(
            fixture.rows("review"),
            ["FAIL review: the review bot has posted no review"],
            "{comment}"
        );
    }
}
