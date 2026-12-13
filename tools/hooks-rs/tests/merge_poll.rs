mod common;

use common::{git, hook, path_with, run, write, LeadRepo, Output};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const GRANT: &str = "GRANT? w-1 aaa Bash gh pr view 7 # MERGED 7 \n";

fn merged(number: u64, branch: &str) -> Value {
    json!({
        "number": number,
        "state": "MERGED",
        "headRefName": branch,
        "isCrossRepository": false,
        "mergeCommit": {"oid": format!("sha{number}")},
    })
}

fn serve(fixture: &LeadRepo, prs: &[Value]) {
    write(
        &fixture.tmp.path().join("gh/pr-list.json"),
        &json!(prs).to_string(),
    );
}

fn inbox(fixture: &LeadRepo) -> PathBuf {
    fixture.tmp.path().join("work/lead-inbox.txt")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read the inbox")
}

fn poll_in(fixture: &LeadRepo, dir: &Path) -> Output {
    let mut command = hook("merge-poll");
    command
        .current_dir(dir)
        .env("PATH", path_with(&[&fixture.tmp.path().join("bin")]))
        .env("AGENT_WORK", fixture.tmp.path().join("work"));
    run(&mut command, "")
}

/// Run the command in the main checkout and check that it succeeds without output.
fn poll(fixture: &LeadRepo) {
    let out = poll_in(fixture, &fixture.repo);
    assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{}", out.stderr);
}

#[test]
fn first_run_appends_one_line_per_merged_branch_of_the_repository() {
    let fixture = LeadRepo::new("merge-poll-first");
    write(&inbox(&fixture), GRANT);
    let mut fork = merged(5, "feature/issue-5");
    fork["isCrossRepository"] = true.into();
    let mut unlisted = merged(6, "feature/issue-6");
    unlisted["mergeCommit"] = Value::Null;
    serve(
        &fixture,
        &[
            merged(9, "feature/issue-9"),
            merged(4, "release/x"),
            fork,
            unlisted,
            merged(8, "featured/x"),
            merged(7, "feature/issue-7"),
        ],
    );
    poll(&fixture);
    assert_eq!(
        read(&inbox(&fixture)),
        format!("{GRANT}MERGED 7 feature/issue-7 sha7\nMERGED 9 feature/issue-9 sha9\n")
    );
    let calls = read(&fixture.tmp.path().join("gh/calls"));
    for part in [
        "pr list ",
        "--state merged",
        "--base main",
        "--search sort:updated-desc",
        "--limit 100",
        "--json number,headRefName,mergeCommit,state,isCrossRepository",
    ] {
        assert!(calls.contains(part), "no {part} in: {calls}");
    }
}

#[test]
fn a_repeat_run_appends_only_what_is_new() {
    let fixture = LeadRepo::new("merge-poll-repeat");
    serve(&fixture, &[merged(12, "feature/issue-12")]);
    poll(&fixture);
    let first = read(&inbox(&fixture));
    assert_eq!(first, "MERGED 12 feature/issue-12 sha12\n");
    poll(&fixture);
    assert_eq!(read(&inbox(&fixture)), first);
    serve(
        &fixture,
        &[merged(12, "feature/issue-12"), merged(1, "feature/issue-1")],
    );
    poll(&fixture);
    assert_eq!(
        read(&inbox(&fixture)),
        format!("{first}MERGED 1 feature/issue-1 sha1\n")
    );
}

#[test]
fn an_append_cut_short_is_not_counted_and_the_next_starts_below_it() {
    let fixture = LeadRepo::new("merge-poll-cut");
    write(&inbox(&fixture), "MERGED 9 feat");
    serve(&fixture, &[merged(9, "feature/issue-9")]);
    poll(&fixture);
    assert_eq!(
        read(&inbox(&fixture)),
        "MERGED 9 feat\nMERGED 9 feature/issue-9 sha9\n"
    );
}

#[test]
fn a_closed_unmerged_pr_gets_no_line() {
    let fixture = LeadRepo::new("merge-poll-closed");
    let mut closed = merged(2, "feature/issue-2");
    closed["state"] = "CLOSED".into();
    serve(&fixture, &[closed, merged(3, "feature/issue-3")]);
    poll(&fixture);
    assert_eq!(read(&inbox(&fixture)), "MERGED 3 feature/issue-3 sha3\n");
}

#[test]
fn reads_the_prefix_and_the_trunk_from_the_project() {
    let fixture = LeadRepo::new("merge-poll-config");
    write(
        &fixture.repo.join(".claude/project.env"),
        "WORKTREE_BRANCH_PREFIX=task\nGIT_TRUNK=trunk\n",
    );
    serve(
        &fixture,
        &[merged(2, "feature/issue-2"), merged(3, "task/issue-3")],
    );
    poll(&fixture);
    assert_eq!(read(&inbox(&fixture)), "MERGED 3 task/issue-3 sha3\n");
    let calls = read(&fixture.tmp.path().join("gh/calls"));
    assert!(calls.contains("--base trunk"), "{calls}");
}

#[test]
fn a_gh_failure_writes_no_line() {
    let fixture = LeadRepo::new("merge-poll-gh");
    let out = poll_in(&fixture, &fixture.repo);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("gh pr list failed"), "{}", out.stderr);
    assert!(fixture.tmp.path().join("gh/calls").exists());
    assert!(!inbox(&fixture).exists());

    write(&inbox(&fixture), GRANT);
    write(&fixture.tmp.path().join("gh/pr-list.json"), "[{");
    let out = poll_in(&fixture, &fixture.repo);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("gh pr list"), "{}", out.stderr);
    assert_eq!(read(&inbox(&fixture)), GRANT);
}

#[test]
fn an_inbox_it_cannot_read_gets_no_line() {
    let fixture = LeadRepo::new("merge-poll-unreadable");
    serve(&fixture, &[merged(3, "feature/issue-3")]);
    write(&inbox(&fixture), GRANT);
    let mode = |mode| {
        std::fs::set_permissions(inbox(&fixture), std::fs::Permissions::from_mode(mode))
            .expect("set the inbox mode")
    };
    mode(0o200);
    let out = poll_in(&fixture, &fixture.repo);
    mode(0o600);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("lead-inbox.txt"), "{}", out.stderr);
    assert_eq!(read(&inbox(&fixture)), GRANT);
}

#[test]
fn refuses_to_run_inside_a_worktree() {
    let fixture = LeadRepo::new("merge-poll-worktree");
    let tree = fixture.repo.join(".worktrees/issue-1");
    std::fs::create_dir_all(&tree).expect("create the worktree directory");
    let out = poll_in(&fixture, &tree);
    assert_eq!(out.code, 2);
    assert!(
        out.stderr.contains("not inside .worktrees/"),
        "{}",
        out.stderr
    );
    assert!(!fixture.tmp.path().join("gh/calls").exists());
}

#[test]
fn a_worktree_config_stops_it_before_gh_runs() {
    let fixture = LeadRepo::new("merge-poll-worktree-config");
    serve(&fixture, &[merged(3, "feature/issue-3")]);
    git(
        &fixture.repo,
        &["config", "extensions.worktreeConfig", "true"],
    );
    let out = poll_in(&fixture, &fixture.repo);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert!(out.stderr.contains("worktreeConfig"), "{}", out.stderr);
    assert!(!fixture.tmp.path().join("gh/calls").exists());
    assert!(!inbox(&fixture).exists());
}

/// The approved-plans lines of a PR merged from `feature/issue-3`: its own, one of another
/// branch and one of the same branch for another repository.
fn plan_lines(fixture: &LeadRepo) -> [String; 3] {
    let url = fixture.tmp.path().join("origin.git").display().to_string();
    [
        format!("feature/issue-3 {url} issue-3\n"),
        format!("feature/issue-30 {url} issue-30\n"),
        "feature/issue-3 git@github.com:o/other.git issue-3\n".to_owned(),
    ]
}

#[test]
fn a_reported_merge_drops_its_plan_line_from_the_state_directorys_file() {
    let fixture = LeadRepo::new("merge-poll-plans");
    let plans = fixture.tmp.path().join("work/approved-plans");
    let [own, branch, repository] = plan_lines(&fixture);
    write(&plans, &format!("{own}{branch}{repository}"));
    serve(&fixture, &[merged(3, "feature/issue-3")]);
    poll(&fixture);
    assert_eq!(read(&plans), format!("{branch}{repository}"));
    // A merge already reported leaves a later approval of the same name alone.
    write(&plans, &own);
    poll(&fixture);
    assert_eq!(read(&plans), own);
}

// The workers are named the state directory's file, whatever the lead's variable names.
#[test]
fn a_reported_merge_drops_its_plan_line_from_both_files_when_another_is_named() {
    let fixture = LeadRepo::new("merge-poll-named-plans");
    let plans = fixture.tmp.path().join("plans");
    let state = fixture.tmp.path().join("work/approved-plans");
    let [own, branch, _] = plan_lines(&fixture);
    write(&plans, &format!("{own}{branch}"));
    write(&state, &format!("{own}{branch}"));
    serve(&fixture, &[merged(3, "feature/issue-3")]);
    let mut command = hook("merge-poll");
    command
        .current_dir(&fixture.repo)
        .env("PATH", path_with(&[&fixture.tmp.path().join("bin")]))
        .env("AGENT_WORK", fixture.tmp.path().join("work"))
        .env("AGENT_APPROVED_PLANS", &plans);
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(read(&plans), branch);
    assert_eq!(read(&state), branch);
}

#[test]
fn each_merge_of_one_poll_drops_its_plan_line() {
    let fixture = LeadRepo::new("merge-poll-two-plans");
    let plans = fixture.tmp.path().join("work/approved-plans");
    let [own, _, repository] = plan_lines(&fixture);
    let second = own.replace("issue-3", "issue-4");
    write(&plans, &format!("{own}{second}{repository}"));
    serve(
        &fixture,
        &[merged(3, "feature/issue-3"), merged(4, "feature/issue-4")],
    );
    poll(&fixture);
    assert_eq!(read(&plans), repository);
}

#[test]
fn a_merge_with_no_plan_line_leaves_the_plans_file_as_it_is() {
    let fixture = LeadRepo::new("merge-poll-plans-untouched");
    let plans = fixture.tmp.path().join("work/approved-plans");
    let [_, branch, _] = plan_lines(&fixture);
    // No final newline: a rewrite would add one.
    let text = branch.trim_end();
    write(&plans, text);
    serve(&fixture, &[merged(3, "feature/issue-3")]);
    poll(&fixture);
    assert_eq!(read(&plans), text);
}

#[test]
fn the_dropped_plan_line_is_the_push_urls_not_the_fetch_urls() {
    let fixture = LeadRepo::new("merge-poll-split-url");
    let plans = fixture.tmp.path().join("work/approved-plans");
    let [fetch, _, _] = plan_lines(&fixture);
    let push = "git@github.com:o/repo.git";
    git(
        &fixture.repo,
        &["remote", "set-url", "--push", "origin", push],
    );
    write(&plans, &format!("feature/issue-3 {push} issue-3\n{fetch}"));
    serve(&fixture, &[merged(3, "feature/issue-3")]);
    poll(&fixture);
    assert_eq!(read(&plans), fetch);
}

#[test]
fn a_merge_with_no_push_url_is_left_unreported() {
    let fixture = LeadRepo::new("merge-poll-no-url");
    git(&fixture.repo, &["remote", "remove", "origin"]);
    serve(&fixture, &[merged(3, "feature/issue-3")]);
    let out = poll_in(&fixture, &fixture.repo);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert!(out.stderr.contains("no push URL"), "{}", out.stderr);
    assert!(!inbox(&fixture).exists());
}

#[test]
fn a_plan_line_it_cannot_drop_leaves_the_merge_unreported() {
    let fixture = LeadRepo::new("merge-poll-plans-stuck");
    std::fs::create_dir_all(fixture.tmp.path().join("work/approved-plans"))
        .expect("put a directory in the way");
    serve(&fixture, &[merged(3, "feature/issue-3")]);
    let out = poll_in(&fixture, &fixture.repo);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert!(out.stderr.contains("approved-plans"), "{}", out.stderr);
    assert!(!inbox(&fixture).exists());
}

#[test]
fn gh_runs_with_git_held_to_the_main_checkout() {
    let fixture = LeadRepo::new("merge-poll-pin");
    serve(&fixture, &[]);
    let gh = fixture.tmp.path().join("bin/gh");
    let env = fixture.tmp.path().join("gh/env");
    write(
        &gh,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$GIT_DIR\" \"$GIT_COMMON_DIR\" \"$GIT_WORK_TREE\" > '{}'\necho '[]'\n",
            env.display()
        ),
    );
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755))
        .expect("chmod the gh stub");
    poll(&fixture);
    let repo = fixture.repo.canonicalize().expect("resolve the repository");
    let git_dir = repo.join(".git");
    assert_eq!(
        read(&env),
        format!(
            "{}\n{}\n{}\n",
            git_dir.display(),
            git_dir.display(),
            repo.display()
        )
    );
}
