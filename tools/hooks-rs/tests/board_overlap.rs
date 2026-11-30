mod common;

use common::{git, git_stdout, head_state, ready_pr, write, LeadRepo};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

const ABSENT: &str = "0123456789abcdef0123456789abcdef01234567";

/// Add `.worktrees/<name>` on a new branch `feature/<name>` cut from main.
fn add_worktree(fixture: &LeadRepo, name: &str) -> PathBuf {
    let (branch, dir) = (format!("feature/{name}"), format!(".worktrees/{name}"));
    git(
        &fixture.repo,
        &["worktree", "add", "-q", "-b", &branch, &dir, "main"],
    );
    fixture.repo.join(dir)
}

/// Commit `text` as `file` in the worktree and return the new head.
fn commit(worktree: &Path, file: &str, text: &str) -> String {
    write(&worktree.join(file), text);
    git(worktree, &["add", file]);
    git(worktree, &["commit", "-qm", file]);
    git_stdout(worktree, &["rev-parse", "HEAD"])
}

/// Serve `prs` and return the board's overlap rows.
fn overlaps(fixture: &LeadRepo, prs: &[Value]) -> Vec<String> {
    fixture.serve(prs, &head_state("SUCCESS", "no blocking issues", &[]));
    let out = fixture.board(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    out.stdout
        .lines()
        .filter(|line| line.starts_with("overlap: "))
        .map(str::to_owned)
        .collect()
}

#[test]
fn names_the_two_prs_that_change_a_file() {
    let fixture = LeadRepo::new("overlap-prs");
    git(
        &fixture.repo,
        &["checkout", "-q", "-b", "feature/issue-2", "main"],
    );
    commit(&fixture.repo, "g", "two\n");
    let second = commit(&fixture.repo, "alone", "x\n");
    git(&fixture.repo, &["checkout", "-q", "main"]);
    let mut other = ready_pr(10, &second);
    other["headRefName"] = json!("feature/issue-2");
    let rows = overlaps(&fixture, &[other, ready_pr(2, &fixture.head)]);
    assert_eq!(rows, ["overlap: g | #2, #10"]);
}

#[test]
fn counts_a_worktree_s_commits_and_uncommitted_files() {
    let fixture = LeadRepo::new("overlap-worktrees");
    commit(&add_worktree(&fixture, "issue-2"), "g", "two\n");
    write(&add_worktree(&fixture, "issue-3").join("g"), "three\n");
    let rows = overlaps(&fixture, &[ready_pr(1, &fixture.head)]);
    assert_eq!(rows, ["overlap: g | #1, wt:issue-2, wt:issue-3"]);
}

#[test]
fn a_planted_replace_ref_does_not_hide_a_pr_s_files() {
    let fixture = LeadRepo::new("overlap-replace");
    write(&add_worktree(&fixture, "issue-2").join("g"), "two\n");
    // The head read as a child of the trunk's tip that changes nothing.
    let unchanged = git_stdout(
        &fixture.repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit-tree",
            "main^{tree}",
            "-p",
            "main",
            "-m",
            "unchanged",
        ],
    );
    git(&fixture.repo, &["replace", &fixture.head, &unchanged]);
    let range = format!("main...{}", fixture.head);
    let plain = git_stdout(&fixture.repo, &["diff", "--name-only", &range]);
    assert_eq!(plain, "");
    let rows = overlaps(&fixture, &[ready_pr(1, &fixture.head)]);
    assert_eq!(rows, ["overlap: g | #1, wt:issue-2"]);
}

#[test]
fn lists_a_file_inside_an_untracked_directory() {
    let fixture = LeadRepo::new("overlap-untracked-dir");
    for name in ["issue-2", "issue-3"] {
        write(&add_worktree(&fixture, name).join("new dir/file"), name);
    }
    let rows = overlaps(&fixture, &[]);
    assert_eq!(rows, ["overlap: new dir/file | wt:issue-2, wt:issue-3"]);
}

#[test]
fn folds_a_pr_s_own_worktree_into_the_pr() {
    let fixture = LeadRepo::new("overlap-own-worktree");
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
    let own = fixture.repo.join(".worktrees/issue-1");
    write(&own.join("g"), "again\n");
    write(&own.join("f"), "local\n");
    write(&add_worktree(&fixture, "issue-2").join("f"), "two\n");
    let rows = overlaps(&fixture, &[ready_pr(1, &fixture.head)]);
    assert_eq!(rows, ["overlap: f | #1, wt:issue-2"]);
}

#[test]
fn drops_a_committed_file_the_trunk_already_holds() {
    let fixture = LeadRepo::new("overlap-squashed");
    commit(&add_worktree(&fixture, "issue-2"), "g", "shipped\n");
    write(&add_worktree(&fixture, "issue-3").join("g"), "other\n");
    commit(&fixture.repo, "g", "shipped\n");
    git(&fixture.repo, &["push", "-q", "origin", "main"]);
    assert_eq!(overlaps(&fixture, &[]), Vec::<String>::new());
}

#[test]
fn counts_a_committed_rename_under_both_paths() {
    let fixture = LeadRepo::new("overlap-rename");
    let moved = add_worktree(&fixture, "issue-2");
    git(&moved, &["mv", "f", "renamed"]);
    git(&moved, &["commit", "-qm", "rename"]);
    write(&add_worktree(&fixture, "issue-3").join("f"), "three\n");
    write(&add_worktree(&fixture, "issue-4").join("renamed"), "four\n");
    assert_eq!(
        overlaps(&fixture, &[]),
        [
            "overlap: f | wt:issue-2, wt:issue-3",
            "overlap: renamed | wt:issue-2, wt:issue-4"
        ]
    );
}

#[test]
fn counts_a_staged_rename_under_both_paths() {
    let fixture = LeadRepo::new("overlap-staged-rename");
    git(&add_worktree(&fixture, "issue-2"), &["mv", "f", "renamed"]);
    write(&add_worktree(&fixture, "issue-3").join("f"), "three\n");
    write(&add_worktree(&fixture, "issue-4").join("renamed"), "four\n");
    assert_eq!(
        overlaps(&fixture, &[]),
        [
            "overlap: f | wt:issue-2, wt:issue-3",
            "overlap: renamed | wt:issue-2, wt:issue-4"
        ]
    );
}

#[test]
fn leaves_a_worker_s_index_unwritten() {
    let fixture = LeadRepo::new("overlap-index");
    let worktree = add_worktree(&fixture, "issue-2");
    // A timestamp the index does not hold makes a status that may lock the index rewrite it.
    std::fs::File::options()
        .write(true)
        .open(worktree.join("f"))
        .and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(946_684_800)))
        .expect("age the tracked file");
    let index = fixture.repo.join(".git/worktrees/issue-2/index");
    let before = std::fs::read(&index).expect("read the index");
    overlaps(&fixture, &[]);
    let after = std::fs::read(&index).expect("read the index again");
    assert!(before == after, "the board rewrote the worker's index");
}

#[test]
fn says_which_pr_s_files_it_could_not_read() {
    let fixture = LeadRepo::new("overlap-unknown");
    let rows = overlaps(&fixture, &[ready_pr(1, ABSENT)]);
    assert_eq!(rows, ["overlap: unknown for #1"]);
}

#[test]
fn runs_no_relative_fsmonitor_from_a_worker_s_tree() {
    let fixture = LeadRepo::new("overlap-fsmonitor");
    let worktree = add_worktree(&fixture, "issue-2");
    let marker = fixture.tmp.path().join("ran");
    let script = worktree.join("monitor.sh");
    write(
        &script,
        &format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    );
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("make the script executable");
    git(&fixture.repo, &["config", "core.fsmonitor", "./monitor.sh"]);
    overlaps(&fixture, &[]);
    assert!(!marker.exists(), "the board ran the worker's script");
}
