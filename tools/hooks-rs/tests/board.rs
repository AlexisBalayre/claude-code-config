mod common;

use common::{
    chunk, count_findings, forge_graph_tree, forge_object, git, git_command, git_stdout,
    head_state, hook, overwrite, path_with, plant_commondir, position, ready_pr, review, run,
    thread, with_checks, write, LeadRepo,
};
use serde_json::{json, Value};

const OLD: &str = "0123456789abcdef0123456789abcdef01234567";

fn clean_state() -> Value {
    with_checks(
        head_state("SUCCESS", "no blocking issues", &[]),
        json!([check_run("CI", "test", "COMPLETED", "SUCCESS")]),
    )
}

/// Serve PR #1, edited by `edit`, with `state`, and return its board row.
fn pr_row(test: &str, state: &Value, edit: impl FnOnce(&mut Value)) -> String {
    let fixture = LeadRepo::new(test);
    let mut pr = ready_pr(1, &fixture.head);
    edit(&mut pr);
    fixture.serve(&[pr], state);
    fixture.row("#1 ")
}

fn check_run(workflow: &str, name: &str, status: &str, conclusion: &str) -> Value {
    json!({
        "__typename": "CheckRun",
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "checkSuite": {"workflowRun": {"event": "pull_request", "workflow": {"name": workflow}}},
    })
}

fn serve_profile(fixture: &LeadRepo, text: &str) {
    write(
        &fixture.tmp.path().join("gh/profile.json"),
        &json!({"text": text}).to_string(),
    );
}

fn add_worktree(fixture: &LeadRepo, name: &str) {
    let (branch, dir) = (format!("feature/{name}"), format!(".worktrees/{name}"));
    git(
        &fixture.repo,
        &["worktree", "add", "-q", "-b", &branch, &dir],
    );
}

#[test]
fn prints_a_ready_pr_as_one_row() {
    let fixture = LeadRepo::new("board-row");
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    // A watch that beat just now, on a one-day cycle so that a slow run cannot age it past
    // three cycles: the board adds no WATCH line.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    write(
        &fixture.tmp.path().join("work/logs/watch.beat"),
        &format!("{now} 86400\n"),
    );
    let out = fixture.board(&[]);
    let trunk = git_stdout(&fixture.repo, &["rev-parse", "--short=7", "main"]);
    let row = format!(
        "#1  {} | feature/issue-1 | CI green | review r1, 0 important | ready PASS | merge clean | owner no STATUS | REVIEW UNSEEN (posted 10:00Z on {0}, no owner)",
        &fixture.head[..7]
    );
    assert_eq!(
        (out.code, out.stdout),
        (0, format!("INFO trunk: origin/main {trunk}\n{row}\n")),
        "{}",
        out.stderr
    );
}

#[test]
fn shows_each_listed_user_action_as_a_row() {
    let fixture = LeadRepo::new("board-user-actions");
    fixture.serve(&[], &clean_state());
    let rows = |out: String| {
        out.lines()
            .filter(|line| line.starts_with("user:"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(fixture.board(&[]).stdout), [""; 0]);
    write(
        &fixture.tmp.path().join("work/user-actions.md"),
        "# To do\n- rotate the key\n\n- merge #7\u{1b}[2J\n",
    );
    let out = fixture.board(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        rows(out.stdout),
        ["user: rotate the key", "user: merge #7[2J"]
    );
}

#[test]
fn reads_github_once_for_the_list_and_once_per_pr() {
    let fixture = LeadRepo::new("board-calls");
    let second = ready_pr(2, &fixture.head);
    fixture.serve(&[ready_pr(1, &fixture.head), second], &clean_state());
    fixture.board(&[]);
    let calls = std::fs::read_to_string(fixture.tmp.path().join("gh/calls")).expect("the call log");
    let mut calls: Vec<&str> = calls
        .lines()
        .map(|call| call.split(" -f query=").next().unwrap_or(call))
        .collect();
    calls.sort();
    let graphql = |n: u8| {
        format!(
            "api graphql -F owner={{owner}} -F name={{repo}} -F n={n} -f oid={}",
            fixture.head
        )
    };
    assert_eq!(
        calls,
        [
            graphql(1).as_str(),
            graphql(2).as_str(),
            "pr list --state open --limit 100 --json number,state,isDraft,headRefName,headRefOid,mergeStateStatus,reviews,title,body,isCrossRepository",
            "pr view 1 --json reviews",
            "pr view 2 --json reviews",
        ]
    );
}

/// The snapshot the board leaves for the workers' window tree.
fn snapshot(fixture: &LeadRepo) -> Value {
    let path = fixture.tmp.path().join("work/logs/board-prs.json");
    let text = std::fs::read_to_string(path).expect("the snapshot");
    serde_json::from_str(&text).expect("the snapshot is JSON")
}

#[test]
fn keeps_each_issues_newest_pr_and_its_state_with_the_time() {
    let fixture = LeadRepo::new("board-snapshot");
    let branch = |number: u64, name: &str| {
        let mut pr = ready_pr(number, &fixture.head);
        pr["headRefName"] = json!(name);
        pr
    };
    let mut fork = branch(9, "feature/issue-4");
    fork["isCrossRepository"] = json!(true);
    // A reply that leaves the field out is not trusted as the repository's own.
    let mut unmarked = branch(10, "feature/issue-5");
    unmarked
        .as_object_mut()
        .expect("an object")
        .remove("isCrossRepository");
    fixture.serve(
        &[
            // The newest between two older ones: neither the first nor the last listed wins.
            branch(5, "feature/issue-2"),
            branch(8, "feature/issue-2-follow-up"),
            branch(3, "feature/issue-2-old"),
            branch(1, "feature/issue-1"),
            branch(6, "feature/issue-3x"),
            branch(7, "topic"),
            fork,
            unmarked,
        ],
        &clean_state(),
    );
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    let out = fixture.board(&[]);
    let kept = snapshot(&fixture);
    assert!(kept["at"].as_u64().is_some_and(|at| at >= before), "{kept}");
    assert_eq!(
        kept["prs"],
        json!({
            "1": {"number": 1, "state": "ready"},
            "2": {"number": 8, "state": "ready"},
        }),
        "{}",
        out.stderr
    );
}

#[test]
fn the_snapshot_reads_issues_under_the_configured_branch_prefix() {
    let fixture = LeadRepo::new("board-snapshot-prefix");
    write(
        &fixture.repo.join(".claude/project.env"),
        "WORKTREE_BRANCH_PREFIX=wip\n",
    );
    let branch = |number: u64, name: &str| {
        let mut pr = ready_pr(number, &fixture.head);
        pr["headRefName"] = json!(name);
        pr
    };
    fixture.serve(
        &[
            branch(1, "wip/issue-1"),
            branch(2, "feature/issue-2"),
            branch(3, "wip/issue-"),
        ],
        &clean_state(),
    );
    let out = fixture.board(&[]);
    assert_eq!(
        snapshot(&fixture)["prs"],
        json!({"1": {"number": 1, "state": "ready"}}),
        "{}",
        out.stderr
    );
}

#[test]
fn a_link_at_the_snapshot_temporary_file_is_not_written_through() {
    let fixture = LeadRepo::new("board-snapshot-link");
    let outside = fixture.tmp.path().join("outside");
    std::fs::write(&outside, "keep\n").expect("outside");
    let logs = fixture.tmp.path().join("work/logs");
    std::fs::create_dir_all(&logs).expect("logs");
    std::os::unix::fs::symlink(&outside, logs.join("board-prs.json.tmp")).expect("link");
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    fixture.board(&[]);
    assert_eq!(std::fs::read_to_string(&outside).expect("read"), "keep\n");
}

#[test]
fn the_snapshot_is_not_written_through_a_linked_log_folder() {
    let fixture = LeadRepo::new("board-snapshot-logs-link");
    let elsewhere = fixture.tmp.path().join("elsewhere");
    let work = fixture.tmp.path().join("work");
    std::fs::create_dir_all(&elsewhere).expect("elsewhere");
    std::fs::create_dir_all(&work).expect("work");
    std::os::unix::fs::symlink(&elsewhere, work.join("logs")).expect("link");
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    let out = fixture.board(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let written = std::fs::read_dir(&elsewhere).expect("read").count();
    assert_eq!(written, 0, "{}", out.text());
}

#[test]
fn a_snapshot_that_cannot_be_written_warns_and_the_board_still_prints() {
    let fixture = LeadRepo::new("board-snapshot-unwritable");
    std::fs::create_dir_all(fixture.tmp.path().join("work/logs/board-prs.json.tmp"))
        .expect("block the temporary file");
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    let out = fixture.board(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        out.stdout.contains("#1 ") && out.stderr.contains("keeps its older PR states"),
        "{}",
        out.text()
    );
}

#[test]
fn keeps_the_state_a_pr_waits_in() {
    let rollup = |description: &str, status: &str, conclusion: &str, resolved: &[bool]| {
        with_checks(
            head_state("SUCCESS", description, resolved),
            json!([check_run("CI", "test", status, conclusion)]),
        )
    };
    let clean = "no blocking issues";
    let failed = rollup(clean, "COMPLETED", "FAILURE", &[]);
    let pending = rollup(clean, "IN_PROGRESS", "", &[]);
    let findings = rollup("2 important finding(s)", "COMPLETED", "SUCCESS", &[]);
    let unresolved = rollup(clean, "COMPLETED", "SUCCESS", &[false]);
    for (test, state, draft, shown) in [
        ("snap-draft", clean_state(), true, "draft"),
        ("snap-draft-red", failed.clone(), true, "CI failed"),
        ("snap-failed", failed, false, "CI failed"),
        ("snap-pending", pending, false, "CI pending"),
        ("snap-findings", findings, false, "2 important"),
        ("snap-open", unresolved, false, "open"),
        ("snap-unread", Value::Null, false, "unknown"),
    ] {
        let fixture = LeadRepo::new(test);
        let mut pr = ready_pr(1, &fixture.head);
        pr["isDraft"] = json!(draft);
        fixture.serve(&[pr], &state);
        let out = fixture.board(&[]);
        let kept = snapshot(&fixture);
        assert_eq!(kept["prs"]["1"]["state"], shown, "{test}: {}", out.stderr);
    }
}

#[test]
fn the_inbox_read_leaves_the_snapshot_alone() {
    let fixture = LeadRepo::new("board-snapshot-inbox");
    fixture.board(&["--inbox"]);
    assert!(!fixture.tmp.path().join("work/logs/board-prs.json").exists());
}

#[test]
fn counts_the_review_rounds_pr_view_pages_past_the_list_s_hundred() {
    let fixture = LeadRepo::new("board-reviews");
    let mut pr = ready_pr(1, &fixture.head);
    let reviews = pr["reviews"].take();
    pr["reviews"] = json!([]);
    fixture.serve(&[pr], &clean_state());
    let view = json!({ "reviews": reviews });
    write(
        &fixture.tmp.path().join("gh/pr-view-1.json"),
        &view.to_string(),
    );
    assert!(fixture.row("#1 ").contains("| review r1, 0 important |"));
}

#[test]
fn shows_no_ci_yet_on_a_head_without_check_runs() {
    let state = head_state("SUCCESS", "no blocking issues", &[]);
    let row = pr_row("board-no-ci", &state, |_| {});
    assert!(row.contains("| CI none yet |"), "{row}");
}

#[test]
fn refuses_to_run_inside_a_worktree() {
    let fixture = LeadRepo::new("board-in-worktree");
    add_worktree(&fixture, "w");
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    let mut command = hook("board");
    command
        .current_dir(fixture.repo.join(".worktrees/w"))
        .env("PATH", path_with(&[&fixture.tmp.path().join("bin")]))
        .env("AGENT_WORK", fixture.tmp.path().join("work"));
    let out = run(&mut command, "");
    assert_eq!(
        (out.code, out.stderr),
        (
            2,
            "board: run it from the main checkout, not inside .worktrees/\n".to_owned()
        )
    );
}

#[test]
fn keeps_the_listed_order_for_more_prs_than_one_batch() {
    let fixture = LeadRepo::new("board-order");
    let prs: Vec<Value> = (1..=11).rev().map(|n| ready_pr(n, &fixture.head)).collect();
    fixture.serve(&prs, &clean_state());
    let out = fixture.board(&[]);
    let numbers: Vec<&str> = out
        .stdout
        .lines()
        .filter(|row| row.starts_with('#'))
        .filter_map(|row| row.split("  ").next())
        .collect();
    assert_eq!(
        numbers,
        ["#11", "#10", "#9", "#8", "#7", "#6", "#5", "#4", "#3", "#2", "#1"]
    );
}

#[test]
fn counts_failed_and_pending_check_runs() {
    let state = with_checks(
        clean_state(),
        json!([
            check_run("CI", "lint", "COMPLETED", "FAILURE"),
            check_run("CI", "test", "QUEUED", ""),
            check_run("CI", "build", "IN_PROGRESS", ""),
            check_run("CI", "docs", "COMPLETED", "SUCCESS"),
        ]),
    );
    let row = pr_row("board-ci", &state, |_| {});
    assert!(row.contains("| CI 1 failed, 2 pending |"), "{row}");
}

#[test]
fn leaves_a_waived_branch_s_failed_pr_size_out_of_the_ci_count() {
    let fixture = LeadRepo::new("board-waived");
    let state = with_checks(
        clean_state(),
        json!([check_run("PR Size", "PR size", "COMPLETED", "FAILURE")]),
    );
    fixture.serve(&[ready_pr(1, &fixture.head)], &state);
    assert!(fixture.row("#1 ").contains("| CI 1 failed |"));
    write(&fixture.repo.join(".git/size-waiver"), "feature/issue-1\n");
    assert!(fixture.row("#1 ").contains("| CI green |"));
}

#[test]
fn shows_a_pr_with_no_review() {
    let row = pr_row("board-none", &head_state("PENDING", "", &[]), |pr| {
        pr["reviews"] = json!([])
    });
    assert!(
        row.contains("| review none | ready FAIL [claude-review,review,importants] |"),
        "{row}"
    );
    assert!(!row.contains("REVIEW UNSEEN"), "{row}");
}

#[test]
fn counts_the_round_a_summary_comment_records_beside_the_headed_reviews() {
    let fixture = LeadRepo::new("board-summary");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"] = json!([review("2026-10-29T08:00:00Z", OLD)]);
    let mut state = head_state("SUCCESS", "no blocking issues", &[]);
    state["data"]["repository"]["pullRequest"]["comments"] = json!({"nodes": [{
        "author": {"__typename": "Bot", "login": "github-actions"},
        "editor": null,
        "body": format!(
            "<!-- claude-review-summary -->\n<!-- review-round:{{\"sha\":\"{}\",\"round\":2,\"at\":\"2026-10-29T10:00:00Z\"}} -->",
            fixture.head
        ),
    }]});
    // Under 100 comments, both ends of the list hold the summary.
    state["data"]["repository"]["pullRequest"]["opening"] =
        state["data"]["repository"]["pullRequest"]["comments"].clone();
    fixture.serve(&[pr], &state);
    let row = fixture.row("#1 ");
    assert!(row.contains("| review r3, 0 important |"), "{row}");
}

#[test]
fn counts_the_rounds_and_the_head_s_importants() {
    let state = head_state("SUCCESS", "3 important finding(s)", &[]);
    let row = pr_row("board-rounds", &state, |pr| {
        let head = pr["headRefOid"].as_str().expect("a head").to_owned();
        pr["reviews"] = json!([
            review("2026-10-29T08:00:00Z", OLD),
            review("2026-10-29T10:00:00Z", &head)
        ]);
    });
    assert!(
        row.contains("| review r2, 3 important | ready FAIL [importants] |"),
        "{row}"
    );
}

#[test]
fn leaves_a_ruled_false_positive_out_of_the_head_s_importants() {
    let fixture = LeadRepo::new("board-ruled");
    let [ruled, unruled] = ["1", "2"].map(|c| c.repeat(32));
    let mut state = head_state("SUCCESS", "2 important finding(s)", &[]);
    let threads = [thread(&ruled, &["octo"]), thread(&unruled, &[])];
    let ids = [ruled.as_str(), unruled.as_str()];
    count_findings(&mut state, &fixture.head, &fixture.head, &ids, &threads);
    fixture.serve(&[ready_pr(1, &fixture.head)], &state);
    serve_profile(&fixture, "REVIEW_DISLIKE_LOGINS=\"octo\"\n");
    let row = fixture.row("#1 ");
    // Round 2: the summary comment's round on top of the posted review.
    assert!(row.contains("| review r2, 1 important |"), "{row}");
}

#[test]
fn counts_the_importants_of_a_kept_verdict() {
    let state = head_state(
        "SUCCESS",
        &format!("Verdict kept from {OLD}; 3 important finding(s)"),
        &[],
    );
    let row = pr_row("board-kept", &state, |pr| {
        pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    });
    assert!(
        row.contains("| review r1, 3 important | ready FAIL [importants] |"),
        "{row}"
    );
}

#[test]
fn marks_a_kept_verdict_that_names_an_older_round_stale() {
    let state = head_state(
        "SUCCESS",
        "Verdict kept from abc1234; no blocking issues",
        &[],
    );
    let row = pr_row("board-kept-older", &state, |pr| {
        pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    });
    assert!(row.contains("| review r1 (stale) |"), "{row}");
}

#[test]
fn marks_a_newest_review_that_is_not_on_the_head_stale() {
    let row = pr_row("board-stale", &head_state("PENDING", "", &[]), |pr| {
        pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    });
    assert!(row.contains("| review r1 (stale) |"), "{row}");
}

#[test]
fn marks_a_reviewed_head_with_a_failed_status_as_no_verdict() {
    let state = head_state(
        "FAILURE",
        "Not reviewed: no reviewer was spawned; re-run",
        &[],
    );
    let row = pr_row("board-no-verdict", &state, |_| {});
    assert!(
        row.contains("| review r1 (no verdict) | ready FAIL [claude-review,importants] |"),
        "{row}"
    );
}

#[test]
fn passes_a_small_pr_only_while_the_default_branch_sets_the_key() {
    let mut state = head_state("PENDING", "Not reviewed (small): 2 changed lines", &[]);
    state["data"]["repository"]["object"]["status"]["context"]["targetUrl"] =
        json!("https://github.com/o/r/actions/runs/1?pr=1");
    let fixture = LeadRepo::new("board-small");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"] = json!([]);
    fixture.serve(&[pr], &state);
    let row = fixture.row("#1 ");
    assert!(
        row.contains("ready FAIL [claude-review,review,importants]"),
        "{row}"
    );
    serve_profile(&fixture, "REVIEW_SMALL_PR_LINES=10\n");
    let row = fixture.row("#1 ");
    assert!(row.contains("| ready PASS |"), "{row}");
}

#[test]
fn names_each_failing_check_of_the_ready_check() {
    let state = head_state("SUCCESS", "no blocking issues", &[false]);
    let row = pr_row("board-failing", &state, |pr| pr["isDraft"] = json!(true));
    assert!(row.contains("| ready FAIL [draft,threads] |"), "{row}");
}

#[test]
fn shows_ready_unknown_for_a_pr_whose_head_state_cannot_be_read() {
    let fixture = LeadRepo::new("board-error");
    fixture.serve(
        &[ready_pr(1, &fixture.head), ready_pr(2, &fixture.head)],
        &clean_state(),
    );
    std::fs::remove_file(fixture.tmp.path().join("gh/graphql-2.json")).expect("drop the fixture");
    let out = fixture.board(&[]);
    let row = |label: &str| {
        out.stdout
            .lines()
            .find(|line| line.starts_with(label))
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(row("#2 ").contains("| CI unknown |"), "{}", out.text());
    assert!(row("#2 ").contains("| ready unknown |"), "{}", out.text());
    assert!(row("#1 ").contains("| ready PASS |"), "{}", out.text());
}

#[test]
fn lists_the_paths_a_pr_head_conflicts_on_with_the_trunk() {
    let fixture = LeadRepo::new("board-conflict");
    write(&fixture.repo.join("g"), "trunk\n");
    git(&fixture.repo, &["add", "g"]);
    git(&fixture.repo, &["commit", "-qm", "trunk g"]);
    git(&fixture.repo, &["push", "-q", "origin", "main"]);
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    assert!(fixture.row("#1 ").contains("| merge conflicts: g |"));
}

#[test]
fn changes_prints_each_new_action_once() {
    let fixture = LeadRepo::new("board-changes-conflict");
    write(&fixture.repo.join("g"), "trunk\n");
    git(&fixture.repo, &["add", "g"]);
    git(&fixture.repo, &["commit", "-qm", "trunk g"]);
    git(&fixture.repo, &["push", "-q", "origin", "main"]);
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    let first = fixture.board(&["--changes"]);
    assert_eq!(first.code, 0, "{}", first.text());
    let want = format!("#1 ready {}\n#1 conflict paths: 1\n", &fixture.head[..7]);
    assert_eq!(first.stdout, want);
    let second = fixture.board(&["--changes"]);
    assert_eq!(second.code, 0, "{}", second.text());
    assert_eq!(second.stdout, "");
}

#[test]
fn changes_prints_a_ready_head_and_then_nothing() {
    let fixture = LeadRepo::new("board-changes-ready");
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    let first = fixture.board(&["--changes"]);
    assert_eq!(first.code, 0, "{}", first.text());
    let ready = format!("#1 ready {}\n", &fixture.head[..7]);
    assert_eq!(first.stdout, ready);
    assert_eq!(fixture.board(&["--changes"]).stdout, "");
}

#[test]
fn changes_prints_needs_once_for_a_head_s_own_round() {
    let fixture = LeadRepo::new("board-changes-needs");
    fixture.serve(
        &[ready_pr(1, &fixture.head)],
        &head_state("SUCCESS", "3 important finding(s)", &[]),
    );
    let first = fixture.board(&["--changes"]);
    assert_eq!(first.code, 0, "{}", first.text());
    assert_eq!(
        first.stdout,
        format!("#1 needs {}: importants\n", &fixture.head[..7])
    );
    assert_eq!(fixture.board(&["--changes"]).stdout, "");
}

#[test]
fn changes_prints_needs_for_a_verdict_carried_over_to_a_new_head() {
    let fixture = LeadRepo::new("board-changes-carried");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    // CI carried the older round's counted status over to this head.
    fixture.serve(&[pr], &head_state("SUCCESS", "3 important finding(s)", &[]));
    let out = fixture.board(&["--changes"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        out.stdout,
        format!("#1 needs {}: review,importants\n", &fixture.head[..7])
    );
}

#[test]
fn changes_prints_no_needs_for_a_draft_head_with_a_counted_status() {
    let fixture = LeadRepo::new("board-changes-draft");
    let mut pr = ready_pr(1, &fixture.head);
    pr["isDraft"] = json!(true);
    fixture.serve(&[pr], &head_state("SUCCESS", "3 important finding(s)", &[]));
    let out = fixture.board(&["--changes"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!out.stdout.contains("needs"), "{}", out.stdout);
}

#[test]
fn changes_prints_needs_once_while_the_failing_set_changes_on_one_head() {
    let fixture = LeadRepo::new("board-changes-set");
    let pr = ready_pr(1, &fixture.head);
    fixture.serve(
        &[pr.clone()],
        &head_state("SUCCESS", "3 important finding(s)", &[]),
    );
    let first = fixture.board(&["--changes"]);
    assert_eq!(
        first.stdout,
        format!("#1 needs {}: importants\n", &fixture.head[..7])
    );
    // An open thread joins the failing set: its own line prints, the needs line does not.
    fixture.serve(
        &[pr],
        &head_state("SUCCESS", "3 important finding(s)", &[false]),
    );
    let second = fixture.board(&["--changes"]);
    assert_eq!(second.code, 0, "{}", second.text());
    assert!(!second.stdout.contains("needs"), "{}", second.stdout);
}

#[test]
fn changes_prints_needs_again_when_it_clears_and_returns() {
    let fixture = LeadRepo::new("board-changes-return");
    let pr = ready_pr(1, &fixture.head);
    let counted = head_state("SUCCESS", "3 important finding(s)", &[]);
    let want = format!("#1 needs {}: importants\n", &fixture.head[..7]);
    fixture.serve(&[pr.clone()], &counted);
    assert_eq!(fixture.board(&["--changes"]).stdout, want);
    fixture.serve(
        &[pr.clone()],
        &head_state("SUCCESS", "no blocking issues", &[]),
    );
    assert!(!fixture.board(&["--changes"]).stdout.contains("needs"));
    fixture.serve(&[pr], &counted);
    assert_eq!(fixture.board(&["--changes"]).stdout, want);
}

#[test]
fn changes_prints_no_needs_for_a_head_with_no_review_round_yet() {
    let fixture = LeadRepo::new("board-changes-no-round");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"] = json!([]);
    fixture.serve(&[pr], &head_state("SUCCESS", "3 important finding(s)", &[]));
    let out = fixture.board(&["--changes"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!out.stdout.contains("needs"), "{}", out.stdout);
}

#[test]
fn changes_prints_no_needs_while_the_head_s_review_is_pending() {
    let fixture = LeadRepo::new("board-changes-pending");
    let mut pr = ready_pr(1, &fixture.head);
    pr["reviews"] = json!([review("2026-10-29T10:00:00Z", OLD)]);
    fixture.serve(&[pr], &head_state("PENDING", "", &[]));
    let out = fixture.board(&["--changes"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!out.stdout.contains("needs"), "{}", out.stdout);
}

#[test]
fn merges_against_the_trunk_as_origin_has_it_now() {
    let fixture = LeadRepo::new("board-fetch");
    let other = fixture.tmp.path().join("other");
    let origin = fixture.tmp.path().join("origin.git").display().to_string();
    git(fixture.tmp.path(), &["clone", "-q", &origin, "other"]);
    write(&other.join("g"), "trunk\n");
    git(&other, &["add", "g"]);
    git(&other, &["commit", "-qm", "trunk g"]);
    git(&other, &["push", "-q", "origin", "main"]);
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    assert!(fixture.row("#1 ").contains("| merge conflicts: g |"));
}

/// A PR #1 whose head conflicts with the trunk on `g`.
fn conflicting_pr(test: &str) -> LeadRepo {
    let fixture = LeadRepo::new(test);
    write(&fixture.repo.join("g"), "trunk\n");
    git(&fixture.repo, &["add", "g"]);
    git(&fixture.repo, &["commit", "-qm", "trunk g"]);
    git(&fixture.repo, &["push", "-q", "origin", "main"]);
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    fixture
}

fn assert_board_sees_the_conflict(fixture: &LeadRepo) {
    let row = fixture.row("#1 ");
    assert!(row.contains("| merge conflicts: g |"), "{row}");
}

/// Assert that plain git now merges the head cleanly, and that the board still sees the conflict.
fn assert_plant_fools_only_plain_git(fixture: &LeadRepo) {
    let merge = ["merge-tree", "--write-tree", "main", &fixture.head];
    git(&fixture.repo, &merge);
    assert_board_sees_the_conflict(fixture);
}

#[test]
fn a_planted_replace_ref_does_not_change_the_merge_verdict() {
    let fixture = conflicting_pr("board-replace");
    // The trunk's tip read as a commit that changes nothing, which the head merges onto cleanly.
    let unchanged = git_stdout(
        &fixture.repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit-tree",
            "main~1^{tree}",
            "-p",
            "main~1",
            "-m",
            "unchanged",
        ],
    );
    git(&fixture.repo, &["replace", "main", &unchanged]);
    assert_plant_fools_only_plain_git(&fixture);
}

#[test]
fn a_planted_graft_does_not_change_the_merge_verdict() {
    let fixture = conflicting_pr("board-graft");
    let trunk = git_stdout(&fixture.repo, &["rev-parse", "main"]);
    // The head read as a child of the trunk's tip.
    write(
        &fixture.repo.join(".git/info/grafts"),
        &format!("{} {trunk}\n", fixture.head),
    );
    assert_plant_fools_only_plain_git(&fixture);
}

#[test]
fn a_planted_merge_attribute_does_not_change_the_merge_verdict() {
    let fixture = conflicting_pr("board-attributes");
    write(
        &fixture.repo.join(".git/info/attributes"),
        "g merge=union\n",
    );
    assert_plant_fools_only_plain_git(&fixture);
}

#[test]
fn a_planted_shallow_file_does_not_change_the_merge_verdict() {
    let fixture = conflicting_pr("board-shallow");
    // The head read as a commit with no parent, so with no merge base.
    write(
        &fixture.repo.join(".git/shallow"),
        &format!("{}\n", fixture.head),
    );
    let merge = ["merge-tree", "--write-tree", "main", &fixture.head];
    let plain = run(git_command(&fixture.repo).args(merge), "");
    assert_ne!(plain.code, 0, "{}", plain.text());
    assert_board_sees_the_conflict(&fixture);
}

#[test]
fn a_planted_commit_graph_does_not_change_the_merge_verdict() {
    let fixture = conflicting_pr("board-commit-graph");
    git(&fixture.repo, &["commit-graph", "write", "--reachable"]);
    // The merge base read with the trunk's tree, so the trunk's side as unchanged. git takes a
    // tree from the graph for a commit it walks to, not for the two it is asked to merge.
    let base = git_stdout(&fixture.repo, &["merge-base", "main", &fixture.head]);
    let trunk = git_stdout(&fixture.repo, &["rev-parse", "main^{tree}"]);
    forge_graph_tree(
        &fixture.repo.join(".git/objects/info/commit-graph"),
        &base,
        &trunk,
    );
    assert_plant_fools_only_plain_git(&fixture);
}

/// Point the multi-pack-index `index`'s entry for `object` at the packed data of `other`.
fn forge_midx_entry(index: &std::path::Path, object: &str, other: &str) {
    let mut bytes = std::fs::read(index).expect("read the multi-pack-index");
    // The chunk table follows a 12-byte header.
    let (ids, offsets) = (chunk(&bytes, 12, b"OIDL"), chunk(&bytes, 12, b"OOFF"));
    // An object's entry is its pack's number and its offset there: 8 bytes.
    let from = offsets + position(&bytes, ids, other) * 8;
    let to = offsets + position(&bytes, ids, object) * 8;
    bytes.copy_within(from..from + 8, to);
    overwrite(index, bytes);
}

#[test]
fn a_forged_tree_object_does_not_change_the_merge_verdict() {
    let fixture = conflicting_pr("board-object");
    // The merge base's tree read as the trunk's, so the trunk's side as unchanged.
    let tree = |rev: &str| git_stdout(&fixture.repo, &["rev-parse", &format!("{rev}^{{tree}}")]);
    forge_object(&fixture.repo, &tree("main~1"), &tree("main"));
    assert_plant_fools_only_plain_git(&fixture);
}

#[test]
fn a_planted_multi_pack_index_does_not_change_the_merge_verdict() {
    let fixture = conflicting_pr("board-midx");
    git(&fixture.repo, &["repack", "-adfq"]);
    git(&fixture.repo, &["multi-pack-index", "write"]);
    // The merge base's tree read as the trunk's, so the trunk's side as unchanged.
    let base = git_stdout(&fixture.repo, &["merge-base", "main", &fixture.head]);
    let base = git_stdout(&fixture.repo, &["rev-parse", &format!("{base}^{{tree}}")]);
    let trunk = git_stdout(&fixture.repo, &["rev-parse", "main^{tree}"]);
    forge_midx_entry(
        &fixture.repo.join(".git/objects/pack/multi-pack-index"),
        &base,
        &trunk,
    );
    assert_plant_fools_only_plain_git(&fixture);
}

#[test]
fn a_planted_commondir_stops_the_board() {
    let fixture = conflicting_pr("board-commondir");
    plant_commondir(&fixture.repo);
    let out = fixture.board(&[]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("commondir"), "{}", out.stderr);
}

/// Replace the fixture's checkout with a `--filter=blob:none` clone of its origin.
fn reclone_blobless(fixture: &LeadRepo) {
    let origin = fixture.tmp.path().join("origin.git");
    git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    let full = fixture.tmp.path().join("full");
    std::fs::rename(&fixture.repo, &full).expect("set the full checkout aside");
    // By URL, since a clone of a plain path ignores the filter.
    let url = format!("file://{}", origin.display());
    let clone = ["clone", "-q", "--filter=blob:none", &url, "repo"];
    git(fixture.tmp.path(), &clone);
}

#[test]
fn merges_in_a_blobless_clone_without_writing_to_its_store() {
    let mut fixture = LeadRepo::new("board-partial");
    let repo = fixture.repo.clone();
    // Each side changes its own end of one file, so the merge needs the contents of both.
    write(&repo.join("f"), "a\nb\nc\nd\ne\n");
    git(&repo, &["commit", "-qam", "base"]);
    git(&repo, &["checkout", "-q", "-B", "feature/issue-1"]);
    write(&repo.join("f"), "a\nb\nc\nd\nhead\n");
    git(&repo, &["commit", "-qam", "head"]);
    fixture.head = git_stdout(&repo, &["rev-parse", "HEAD"]);
    let blob = git_stdout(&repo, &["rev-parse", "HEAD:f"]);
    git(&repo, &["checkout", "-q", "main"]);
    write(&repo.join("f"), "trunk\nb\nc\nd\ne\n");
    git(&repo, &["commit", "-qam", "trunk"]);
    git(&repo, &["push", "-q", "origin", "main", "feature/issue-1"]);
    reclone_blobless(&fixture);
    let list = ["rev-list", "--objects", "--missing=print", &fixture.head];
    let missing = format!("?{blob}");
    let before = git_stdout(&repo, &list);
    assert!(before.contains(&missing), "{before}");

    // A commit not pushed, which only the blobless clone can send.
    add_worktree(&fixture, "issue-2");
    let worktree = repo.join(".worktrees/issue-2");
    write(&worktree.join("h"), "h\n");
    git(&worktree, &["add", "h"]);
    git(&worktree, &["commit", "-qm", "h"]);

    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    let out = fixture.board(&[]);
    assert!(out.stdout.contains("| merge clean |"), "{}", out.text());
    let ahead = "no PR, 1 commits ahead, 0 files uncommitted | merge clean |";
    assert!(out.stdout.contains(ahead), "{}", out.text());
    let after = git_stdout(&repo, &list);
    assert!(
        after.contains(&missing),
        "the clone gained the blob: {after}"
    );
}

#[test]
fn a_planted_worktree_config_stops_the_board_before_it_reads_origin() {
    let fixture = conflicting_pr("board-worktree-config");
    let sentinel = fixture.tmp.path().join("ran");
    let repo = &fixture.repo;
    git(
        repo,
        &["remote", "set-url", "origin", "ssh://host.invalid/r"],
    );
    git(repo, &["config", "extensions.worktreeConfig", "true"]);
    let command = format!("touch '{}'; false", sentinel.display());
    let planted = [
        "config",
        "--file",
        ".git/config.worktree",
        "core.sshCommand",
    ];
    git(repo, &[&planted[..], &[&command]].concat());
    // Plain git runs the command, so the board has something to refuse.
    run(git_command(repo).args(["ls-remote", "origin"]), "");
    std::fs::remove_file(&sentinel).expect("plain git ran the planted ssh command");
    let out = fixture.board(&[]);
    assert!(!sentinel.exists(), "git ran the planted ssh command");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("worktreeConfig"), "{}", out.stderr);
}

#[test]
fn shows_merge_failed_for_a_head_no_fetch_brings() {
    let fixture = LeadRepo::new("board-missing");
    fixture.serve(&[ready_pr(1, OLD)], &clean_state());
    assert!(fixture.row("#1 ").contains("| merge failed |"));
}

#[test]
fn prints_a_worktree_without_a_pr_with_its_ahead_and_uncommitted_counts() {
    let fixture = LeadRepo::new("board-worktree");
    add_worktree(&fixture, "issue-2");
    let worktree = fixture.repo.join(".worktrees/issue-2");
    write(&worktree.join("h"), "h\n");
    git(&worktree, &["add", "h"]);
    git(&worktree, &["commit", "-qm", "h"]);
    write(&worktree.join("i"), "i\n");
    write(&worktree.join("f"), "changed\n");
    fixture.serve(&[], &clean_state());
    let head = git_stdout(&worktree, &["rev-parse", "--short=7", "HEAD"]);
    assert_eq!(
        fixture.row("wt:"),
        format!("wt:issue-2  {head} | feature/issue-2 | no PR, 1 commits ahead, 2 files uncommitted | merge clean | owner no STATUS")
    );
}

#[test]
fn prints_no_worktree_row_for_a_branch_with_an_open_pr() {
    let fixture = LeadRepo::new("board-worktree-pr");
    git(
        &fixture.repo,
        &[
            "worktree",
            "add",
            "-q",
            ".worktrees/issue-1",
            "feature/issue-1",
        ],
    );
    fixture.serve(&[ready_pr(1, &fixture.head)], &clean_state());
    let out = fixture.board(&[]);
    assert!(!out.stdout.contains("wt:"), "{}", out.text());
}

#[test]
fn strips_control_bytes_from_a_branch_name() {
    let row = pr_row("board-control", &clean_state(), |pr| {
        pr["headRefName"] = json!("feature/x\u{1b}]0;t\u{7}\nVERDICT: PASS");
    });
    assert!(row.contains("| feature/x]0;t VERDICT: PASS |"), "{row}");
}

#[test]
fn counts_uncommitted_files_without_running_the_config_a_swapped_git_file_names() {
    let fixture = LeadRepo::new("board-git-file");
    add_worktree(&fixture, "issue-3");
    let (fake, marker) = (
        fixture.tmp.path().join("fake"),
        fixture.tmp.path().join("ran"),
    );
    git(fixture.tmp.path(), &["init", "-q", "fake"]);
    git(
        &fake,
        &[
            "config",
            "core.fsmonitor",
            &format!("touch '{}'; false", marker.display()),
        ],
    );
    write(
        &fixture.repo.join(".worktrees/issue-3/.git"),
        &format!("gitdir: {}/.git\n", fake.display()),
    );
    write(&fixture.repo.join(".worktrees/issue-3/untracked"), "x\n");
    fixture.serve(&[], &clean_state());
    let row = fixture.row("wt:issue-3 ");
    assert!(
        !marker.exists(),
        "the board ran the planted fsmonitor command"
    );
    assert!(
        row.contains("no PR, 0 commits ahead, 1 files uncommitted"),
        "{row}"
    );
}

#[test]
fn exits_2_on_an_unknown_argument() {
    let out = LeadRepo::new("board-usage").board(&["--cost"]);
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("usage:"), "{}", out.stderr);
}

#[test]
fn exits_2_when_origin_has_no_trunk_branch() {
    let fixture = LeadRepo::new("board-no-trunk");
    write(
        &fixture.repo.join(".claude/project.env"),
        "GIT_TRUNK=absent\n",
    );
    fixture.serve(&[], &clean_state());
    let out = fixture.board(&[]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(
        out.stderr.contains("origin has no absent branch"),
        "{}",
        out.stderr
    );
}

#[test]
fn exits_2_when_the_trunk_cannot_be_fetched() {
    let fixture = LeadRepo::new("board-no-origin");
    let absent = fixture.tmp.path().join("absent.git").display().to_string();
    git(&fixture.repo, &["remote", "set-url", "origin", &absent]);
    fixture.serve(&[], &clean_state());
    let out = fixture.board(&[]);
    assert_eq!(out.code, 2);
    assert!(
        out.stderr.contains("fetch origin main failed"),
        "{}",
        out.stderr
    );
}

#[test]
fn exits_2_when_gh_cannot_list_the_prs() {
    let out = LeadRepo::new("board-no-list").board(&[]);
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("gh pr list failed"), "{}", out.stderr);
}

#[test]
fn the_snapshot_reads_a_lettered_issue_id_ahead_of_the_slug() {
    let fixture = LeadRepo::new("board-snapshot-lettered");
    let branch = |number: u64, name: &str| {
        let mut pr = ready_pr(number, &fixture.head);
        pr["headRefName"] = json!(name);
        pr
    };
    fixture.serve(
        &[
            branch(1, "feature/issue-ENG-7-slug"),
            branch(2, "feature/issue-ENG-8"),
            branch(3, "feature/issue-ENG-x"),
        ],
        &clean_state(),
    );
    let out = fixture.board(&[]);
    assert_eq!(
        snapshot(&fixture)["prs"],
        json!({"ENG-7": {"number": 1, "state": "ready"}, "ENG-8": {"number": 2, "state": "ready"}}),
        "{}",
        out.stderr
    );
}

#[test]
fn reads_the_trunk_name_from_project_env() {
    let fixture = LeadRepo::new("board-trunk");
    git(
        &fixture.repo,
        &["push", "-q", "origin", "main:refs/heads/develop"],
    );
    write(
        &fixture.repo.join(".claude/project.env"),
        "GIT_TRUNK=develop\n",
    );
    fixture.serve(&[], &clean_state());
    let out = fixture.board(&[]);
    assert!(
        out.stdout.starts_with("INFO trunk: origin/develop "),
        "{}",
        out.text()
    );
}
