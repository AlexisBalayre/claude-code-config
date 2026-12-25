mod common;

use common::{head_state, ready_pr, review, LeadRepo};
use serde_json::{json, Value};

const OLD: &str = "0123456789abcdef0123456789abcdef01234567";

/// Serve PR #1, reviewed once on its head at 10:00 UTC.
fn reviewed(test: &str) -> LeadRepo {
    let fixture = LeadRepo::new(test);
    serve(&fixture, ready_pr(1, &fixture.head));
    fixture
}

fn serve(fixture: &LeadRepo, pr: Value) {
    fixture.serve(&[pr], &head_state("SUCCESS", "no blocking issues", &[]));
}

/// Write the handoff file of `worker` with one STATUS line of 2026-10-29 per entry of `lines`.
fn status(fixture: &LeadRepo, worker: &str, lines: &[&str]) {
    let lines: Vec<String> = lines
        .iter()
        .map(|line| format!("STATUS 2026-10-29 {line}\n"))
        .collect();
    let text = lines.concat();
    fixture.handoff(&format!("2026-10-29-{worker}.md"), &text);
}

/// Return the owner column of the row that starts with `label`.
fn owner(fixture: &LeadRepo, label: &str) -> String {
    let row = fixture.row(label);
    let column = row
        .split(" | ")
        .find_map(|column| column.strip_prefix("owner "));
    column.expect("an owner column").to_owned()
}

/// Return the REVIEW UNSEEN tag of PR #1's row, or "" when it has none.
fn unseen(fixture: &LeadRepo) -> String {
    let row = fixture.row("#1 ");
    let tag = row
        .split(" | ")
        .last()
        .filter(|column| column.starts_with("REVIEW UNSEEN"));
    tag.unwrap_or_default().to_owned()
}

fn tag(fixture: &LeadRepo, who: &str) -> String {
    format!(
        "REVIEW UNSEEN (posted 10:00Z on {}, {who})",
        &fixture.head[..7]
    )
}

#[test]
fn names_the_owner_with_its_line_s_time_and_next_step() {
    let fixture = reviewed("status-owner");
    status(
        &fixture,
        "w5-1",
        &["09:59: #1 pushed the fix; next: wait for the review"],
    );
    assert_eq!(
        owner(&fixture, "#1 "),
        "w5-1 2026-10-29 09:59 next: wait for the review"
    );
}

#[test]
fn shows_a_dash_for_a_line_with_no_next_step() {
    let fixture = reviewed("status-no-next");
    status(&fixture, "w5-1", &["09:59: #1 pushed the fix"]);
    assert_eq!(owner(&fixture, "#1 "), "w5-1 2026-10-29 09:59 next: -");
}

#[test]
fn takes_the_newest_line_by_its_time_across_a_worker_s_files() {
    let fixture = reviewed("status-across");
    fixture.handoff(
        "2026-10-28-w5-1.md",
        "STATUS 2026-10-29 09:00: #1 first\nnotes\nSTATUS 2026-10-29 10:00: #1 second; next: ship\n",
    );
    fixture.handoff(
        "2026-10-29-w5-1.md",
        "STATUS 2026-10-29 08:00: #1 older, newer file\n",
    );
    assert_eq!(owner(&fixture, "#1 "), "w5-1 2026-10-29 10:00 next: ship");
}

#[test]
fn takes_the_later_of_two_lines_in_one_minute() {
    let fixture = reviewed("status-tie");
    status(
        &fixture,
        "w5-1",
        &["09:00: #1 one; next: first", "09:00: #1 two; next: second"],
    );
    assert_eq!(owner(&fixture, "#1 "), "w5-1 2026-10-29 09:00 next: second");
}

#[test]
fn judges_a_worker_by_its_newest_line_only() {
    let fixture = reviewed("status-moved-on");
    status(
        &fixture,
        "w5-1",
        &["09:00: #1 opened", "10:00: #2 took another PR"],
    );
    assert_eq!(owner(&fixture, "#1 "), "no STATUS");
}

#[test]
fn skips_a_handoff_file_not_named_for_a_worker() {
    let fixture = reviewed("status-names");
    for file in [
        "2026-10-29-w5-1-plan.md",
        "2026-10-29-lead.md",
        "2026-10-29-W5-1.md",
        "w5-1.md",
        "2026-10-29-w5-1.txt",
    ] {
        fixture.handoff(file, "STATUS 2026-10-29 11:00: #1 plan only\n");
    }
    assert_eq!(owner(&fixture, "#1 "), "no STATUS");
}

#[test]
fn reads_handoffs_under_home_when_agent_work_is_unset() {
    let fixture = reviewed("status-default-dir");
    let home = fixture.tmp.path().join("home");
    common::write(
        &home.join(".agent-work/repo/handoffs/2026-10-29-w5-1.md"),
        "STATUS 2026-10-29 09:59: #1 pushed; next: wait\n",
    );
    let mut command = common::hook("board");
    command
        .current_dir(&fixture.repo)
        .env(
            "PATH",
            common::path_with(&[&fixture.tmp.path().join("bin")]),
        )
        .env("HOME", &home);
    let out = common::run(&mut command, "");
    assert!(
        out.stdout
            .contains("| owner w5-1 2026-10-29 09:59 next: wait"),
        "{}",
        out.text()
    );
}

#[test]
fn names_every_worker_whose_newest_line_names_the_pr() {
    let fixture = reviewed("status-two");
    status(&fixture, "w5-1", &["09:00: #1 opened; next: wait"]);
    status(&fixture, "w7-2", &["09:30: #2 waits on #1 merging"]);
    assert_eq!(
        owner(&fixture, "#1 "),
        "w5-1 2026-10-29 09:00 next: wait; w7-2 2026-10-29 09:30 next: -"
    );
}

#[test]
fn takes_no_line_about_pr_12_for_pr_1() {
    let fixture = reviewed("status-12");
    status(&fixture, "w5-12", &["09:00: #12 opened"]);
    assert_eq!(owner(&fixture, "#1 "), "no STATUS");
}

#[test]
fn names_a_worktree_s_owner_by_its_name_or_its_branch() {
    let fixture = LeadRepo::new("status-worktree");
    common::git(
        &fixture.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "task/second",
            ".worktrees/issue-2",
        ],
    );
    fixture.serve(&[], &json!(null));
    status(&fixture, "w5-2", &["09:00: issue-2 created; next: plan"]);
    status(&fixture, "w6-2", &["09:10: on task/second now"]);
    assert_eq!(
        owner(&fixture, "wt:issue-2 "),
        "w5-2 2026-10-29 09:00 next: plan; w6-2 2026-10-29 09:10 next: -"
    );
}

#[test]
fn takes_no_line_about_issue_22_for_the_worktree_issue_2() {
    let fixture = LeadRepo::new("status-worktree-22");
    common::git(
        &fixture.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature/issue-2",
            ".worktrees/issue-2",
        ],
    );
    fixture.serve(&[], &json!(null));
    status(
        &fixture,
        "w5-22",
        &["09:00: issue-22 created, on feature/issue-22"],
    );
    assert_eq!(owner(&fixture, "wt:issue-2 "), "no STATUS");
}

#[test]
fn strips_control_bytes_from_a_status_line() {
    let fixture = reviewed("status-control");
    status(
        &fixture,
        "w5-1",
        &["10:30: #1 x; next: y\u{1b}]0;t\u{7}\u{1b}[31mred\u{9b}31m\tz\r"],
    );
    assert_eq!(
        owner(&fixture, "#1 "),
        "w5-1 2026-10-29 10:30 next: y]0;t[31mred31m\tz"
    );
}

#[test]
fn tags_a_reviewed_pr_no_worker_leads_a_line_with() {
    let fixture = reviewed("unseen-no-owner");
    assert_eq!(unseen(&fixture), tag(&fixture, "no owner"));
}

#[test]
fn tags_an_owner_whose_line_is_before_the_review() {
    let fixture = reviewed("unseen-before");
    status(&fixture, "w5-1", &["09:59: #1 note; next: wait"]);
    assert_eq!(unseen(&fixture), tag(&fixture, "waits on w5-1"));
}

#[test]
fn tags_an_owner_whose_line_is_in_the_review_s_minute() {
    let fixture = reviewed("unseen-tie");
    status(&fixture, "w5-1", &["10:00: #1 note; next: wait"]);
    assert_eq!(unseen(&fixture), tag(&fixture, "waits on w5-1"));
}

#[test]
fn drops_the_tag_once_the_owner_s_line_is_after_the_review() {
    let fixture = reviewed("unseen-after");
    status(&fixture, "w5-1", &["10:01: #1 note; next: wait"]);
    assert_eq!(unseen(&fixture), "");
}

#[test]
fn keeps_the_tag_when_only_a_bystander_wrote_after_the_review() {
    let fixture = reviewed("unseen-bystander-late");
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    status(&fixture, "w7-2", &["10:05: #2 note, overlaps #1"]);
    assert_eq!(unseen(&fixture), tag(&fixture, "waits on w5-1"));
}

#[test]
fn holds_no_tag_for_a_bystander_s_older_mention() {
    let fixture = reviewed("unseen-bystander-old");
    status(&fixture, "w5-1", &["10:01: #1 note"]);
    status(&fixture, "w7-2", &["09:30: #2 note, overlaps #1"]);
    assert_eq!(unseen(&fixture), "");
}

#[test]
fn waits_on_the_new_owner_only_after_a_hand_over() {
    let fixture = reviewed("unseen-hand-over");
    status(&fixture, "w5-1", &["09:30: #1 note"]);
    status(&fixture, "w7-1", &["09:50: #1 taken over"]);
    assert_eq!(unseen(&fixture), tag(&fixture, "waits on w7-1"));
}

#[test]
fn drops_the_tag_once_the_new_owner_answered_a_handed_over_pr() {
    let fixture = reviewed("unseen-hand-over-seen");
    status(&fixture, "w5-1", &["09:30: #1 note"]);
    status(&fixture, "w7-1", &["10:01: #1 taken over"]);
    assert_eq!(unseen(&fixture), "");
}

#[test]
fn waits_on_both_owners_of_one_minute() {
    let fixture = reviewed("unseen-two");
    status(&fixture, "w7-1", &["09:59: #1 note"]);
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    assert_eq!(unseen(&fixture), tag(&fixture, "waits on w5-1,w7-1"));
}

#[test]
fn makes_no_owner_of_a_line_that_names_the_pr_further_on() {
    let fixture = reviewed("unseen-further-on");
    status(&fixture, "w5-1", &["10:05: handoff written; #1 round 3"]);
    assert_eq!(unseen(&fixture), tag(&fixture, "no owner"));
}

#[test]
fn makes_no_owner_of_pr_1_from_a_line_leading_with_pr_12() {
    let fixture = reviewed("unseen-12");
    status(&fixture, "w5-12", &["10:05: #12 note"]);
    assert_eq!(unseen(&fixture), tag(&fixture, "no owner"));
}

#[test]
fn takes_an_owner_s_newest_leading_line_across_its_files() {
    let fixture = reviewed("unseen-across");
    fixture.handoff(
        "2026-10-28-w5-1.md",
        "STATUS 2026-10-29 10:30: #1 answered\n",
    );
    fixture.handoff("2026-10-29-w5-1.md", "STATUS 2026-10-29 09:00: #1 opened\n");
    assert_eq!(unseen(&fixture), "");
}

#[test]
fn names_the_commit_the_newest_review_is_on_not_the_head() {
    let fixture = LeadRepo::new("unseen-old-commit");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"] = json!([
        review("2026-10-29T10:00:00Z", &fixture.head),
        review("2026-10-29T11:00:00Z", OLD)
    ]);
    serve(&fixture, pr);
    assert_eq!(
        unseen(&fixture),
        "REVIEW UNSEEN (posted 11:00Z on 0123456, no owner)"
    );
}

#[test]
fn names_a_question_mark_for_a_review_with_no_commit() {
    let fixture = LeadRepo::new("unseen-no-commit");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"][0]["commit"] = json!(null);
    serve(&fixture, pr);
    assert_eq!(
        unseen(&fixture),
        "REVIEW UNSEEN (posted 10:00Z on ?, no owner)"
    );
}

fn sent_file(fixture: &LeadRepo) -> String {
    fixture.tmp.path().join("sent").display().to_string()
}

/// Run the board with `--notify` and return the lines it prints after its rows.
fn notices(fixture: &LeadRepo) -> Vec<String> {
    let out = fixture.board(&["--notify", &sent_file(fixture)]);
    assert_eq!(out.code, 0, "{}", out.text());
    let after_rows = out
        .stdout
        .lines()
        .filter(|line| !line.starts_with("INFO ") && !line.starts_with('#'));
    after_rows.map(str::to_owned).collect()
}

fn notice(fixture: &LeadRepo, worker: &str) -> String {
    format!(
        "{worker}\t#1: CI posted its review of commit {} at 10:00Z (review r1, 0 important). Read it and work through its findings. This message comes once per reviewed commit.",
        &fixture.head[..7]
    )
}

#[test]
fn notifies_each_owner_behind_on_a_review() {
    let fixture = reviewed("notify-owners");
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    status(&fixture, "w7-1", &["09:59: #1 note"]);
    assert_eq!(
        notices(&fixture),
        [notice(&fixture, "w5-1"), notice(&fixture, "w7-1")]
    );
}

#[test]
fn records_each_key_it_sends() {
    let fixture = reviewed("notify-record");
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    notices(&fixture);
    let sent = std::fs::read_to_string(sent_file(&fixture)).expect("the sent file");
    assert_eq!(sent, format!("w5-1 #1 {}\n", &fixture.head[..7]));
}

#[test]
fn notifies_once_per_owner_and_reviewed_commit() {
    let fixture = reviewed("notify-once");
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    notices(&fixture);
    assert_eq!(notices(&fixture), [""; 0]);
}

#[test]
fn notifies_only_the_owner_the_sent_file_does_not_hold() {
    let fixture = reviewed("notify-other");
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    status(&fixture, "w7-1", &["09:59: #1 note"]);
    std::fs::write(
        sent_file(&fixture),
        format!("w5-1 #1 {}\n", &fixture.head[..7]),
    )
    .expect("seed the sent file");
    assert_eq!(notices(&fixture), [notice(&fixture, "w7-1")]);
}

#[test]
fn notifies_again_for_a_review_on_another_commit() {
    let fixture = reviewed("notify-new-commit");
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    std::fs::write(sent_file(&fixture), "w5-1 #1 0123456\n").expect("seed the sent file");
    assert_eq!(notices(&fixture), [notice(&fixture, "w5-1")]);
}

#[test]
fn notifies_nobody_about_a_pr_with_no_owner() {
    let fixture = reviewed("notify-no-owner");
    assert_eq!(notices(&fixture), [""; 0]);
}

#[test]
fn tells_the_owner_of_a_review_with_no_commit_that_the_commit_is_unknown() {
    let fixture = LeadRepo::new("notify-no-commit");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"][0]["commit"] = json!(null);
    serve(&fixture, pr);
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    assert_eq!(
        notices(&fixture),
        ["w5-1\t#1: CI posted its review of an unknown commit at 10:00Z (review r1 (stale)). Read it and work through its findings. This message comes once per reviewed commit."]
    );
}

#[test]
fn keys_a_review_with_no_commit_by_its_posted_time() {
    let fixture = LeadRepo::new("notify-no-commit-key");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"][0]["commit"] = json!(null);
    serve(&fixture, pr);
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    notices(&fixture);
    let sent = std::fs::read_to_string(sent_file(&fixture)).expect("the sent file");
    assert_eq!(sent, "w5-1 #1 ?10:00Z\n");
}

#[test]
fn keys_a_notice_by_the_reviewed_commit_not_the_pr_head() {
    let fixture = LeadRepo::new("notify-old-commit");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    serve(&fixture, pr);
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    notices(&fixture);
    let sent = std::fs::read_to_string(sent_file(&fixture)).expect("the sent file");
    assert_eq!(sent, "w5-1 #1 0123456\n");
}

#[test]
fn prints_no_notice_without_the_notify_flag() {
    let fixture = reviewed("notify-off");
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    let out = fixture.board(&[]);
    // No beat: the screen says the watch is down, and prints no notice.
    let lines = out.stdout.lines().filter(|l| !l.starts_with("WATCH "));
    assert_eq!(lines.count(), 2, "{}", out.text());
}

#[test]
fn notify_prints_no_watch_line_with_no_beat_or_a_stale_one() {
    let fixture = reviewed("notify-no-watch-line");
    status(&fixture, "w5-1", &["09:59: #1 note"]);
    let beat = fixture.tmp.path().join("work/watch.beat");
    for beat_text in [None, Some("1\n")] {
        if let Some(text) = beat_text {
            std::fs::write(&beat, text).expect("write the stale beat");
        }
        let sent = fixture.tmp.path().join("sent-watch");
        let out = fixture.board(&["--notify", &sent.display().to_string()]);
        assert_eq!(out.code, 0, "{}", out.text());
        assert!(!out.stdout.contains("WATCH"), "{}", out.text());
        std::fs::remove_file(&sent).expect("reset the sent file");
    }
}

#[test]
fn takes_the_handoff_of_a_worker_named_for_a_lettered_id() {
    let fixture = reviewed("status-lettered");
    status(&fixture, "w5-ENG-12", &["09:00: #1 opened; next: wait"]);
    assert_eq!(
        owner(&fixture, "#1 "),
        "w5-ENG-12 2026-10-29 09:00 next: wait"
    );
}

#[test]
fn exits_2_when_the_sent_file_cannot_be_opened() {
    let fixture = reviewed("notify-unwritable");
    let out = fixture.board(&[
        "--notify",
        &format!("{}/absent/sent", fixture.tmp.path().display()),
    ]);
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("absent/sent"), "{}", out.stderr);
}
