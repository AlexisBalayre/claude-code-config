//! What each command does with a `.claude/project.env` that is there and cannot be read.

mod common;

use common::{
    git, head_state, hook, ready_pr, run, verdict, write, LeadRepo, Output, TempDir, WORKER,
};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

const PROFILE: &str = "GIT_TRUNK=\"develop\"\nFROZEN_PATHS_REGEX=\"^legacy/\"\n";

#[derive(Debug, Clone, Copy)]
enum Broken {
    Closed,
    NotUtf8,
}

const BROKEN: [Broken; 2] = [Broken::Closed, Broken::NotUtf8];

fn spoil(repo: &Path, how: Broken) {
    let file = repo.join(".claude/project.env");
    match how {
        // Running as root reads it anyway, so these tests expect another user.
        Broken::Closed => {
            fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).expect("close the file")
        }
        Broken::NotUtf8 => fs::write(&file, b"GIT_TRUNK=\xff\n").expect("write the bytes"),
    }
}

/// A repository on a feature branch, with a profile.
fn repo(test: &str) -> (TempDir, PathBuf) {
    let tmp = TempDir::new(test);
    let repo = tmp.path().join("repo");
    git(tmp.path(), &["init", "-q", "-b", "feature/x", "repo"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "a"]);
    write(&repo.join(".claude/project.env"), PROFILE);
    (tmp, repo)
}

fn call(mut command: Command, repo: &Path, stdin: &str) -> Output {
    command
        .current_dir(repo)
        .env("CLAUDE_PROJECT_DIR", repo)
        .env("AGENT_FROZEN_ALLOW", "^none/");
    run(&mut command, stdin)
}

fn bash(repo: &Path, line: &str) -> Output {
    let payload = serde_json::json!({"tool_input": {"command": line}});
    call(hook("git-safety"), repo, &payload.to_string())
}

/// Each guard of the issue, run on a call it has to read the profile for.
fn guards(repo: &Path) -> [(&'static str, Output); 5] {
    let edit = serde_json::json!({"tool_name": "Edit", "tool_input": {"file_path": "a.md"}});
    let mut gate = hook("gate-lock");
    gate.arg("true");
    [
        (
            "frozen-paths",
            call(hook("frozen-paths"), repo, &edit.to_string()),
        ),
        ("git-safety", bash(repo, "cd . && git push origin develop2")),
        ("pre-commit", call(hook("pre-commit"), repo, "")),
        ("pre-push", call(hook("pre-push"), repo, "")),
        ("gate-lock", call(gate, repo, "")),
    ]
}

fn names_the_file(name: &str, out: &Output) {
    assert!(
        out.stderr.contains("cannot read") && out.stderr.contains(".claude/project.env"),
        "{name}: {}",
        out.stderr
    );
}

#[test]
fn every_guard_refuses_and_names_the_file() {
    for how in BROKEN {
        let (_tmp, repo) = repo("env-guards");
        spoil(&repo, how);
        for (name, out) in guards(&repo) {
            assert_eq!(out.code, 2, "{how:?} {name}: {}", out.stderr);
            names_the_file(name, &out);
        }
    }
}

#[test]
fn a_missing_file_still_reads_as_empty() {
    let (_tmp, repo) = repo("env-missing");
    fs::remove_file(repo.join(".claude/project.env")).expect("remove the profile");
    for (name, out) in guards(&repo) {
        assert_eq!(out.code, 0, "{name}: {}", out.stderr);
    }
    // A sandbox can leave a file where `.claude` was.
    fs::remove_dir(repo.join(".claude")).expect("remove the folder");
    write(&repo.join(".claude"), "");
    for (name, out) in guards(&repo) {
        assert_eq!(out.code, 0, "{name}: {}", out.stderr);
    }
    // A `.claude` that links to a folder is that folder.
    fs::remove_file(repo.join(".claude")).expect("remove the file");
    fs::create_dir(repo.join("shared")).expect("the folder");
    symlink(repo.join("shared"), repo.join(".claude")).expect("link");
    for (name, out) in guards(&repo) {
        assert_eq!(out.code, 0, "{name}: {}", out.stderr);
    }
}

#[test]
#[allow(unsafe_code)]
fn verify_names_the_file_in_a_folder_it_may_not_search() {
    // Root searches it anyway.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (tmp, repo) = repo("env-unsearchable");
    // Committed, so that a profile taken for missing is refused.
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "profile"]);
    git(&repo, &["worktree", "add", "-q", "-b", "wt", "../wt"]);
    let folder = repo.join(".claude");
    let mode =
        |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).expect("chmod");
    mode(0o000);
    let mut verify = hook("verify");
    verify
        .current_dir(tmp.path().join("wt"))
        .env("HOME", tmp.path())
        .env("VERIFY_SANDBOX", "off")
        .env_remove("AGENT_WORKER");
    let out = run(&mut verify, "");
    mode(0o755);
    assert_eq!(out.code, 1, "{}", out.stderr);
    names_the_file("verify", &out);
    assert!(!out.stderr.contains("commands would run"), "{}", out.stderr);
}

#[test]
fn verify_queue_needs_the_profile_to_run_alone() {
    let (tmp, repo) = repo("env-queue");
    spoil(&repo, Broken::NotUtf8);
    let head = "a".repeat(40);
    let queue = |args: &[&str]| {
        let mut command = hook("verify-queue");
        command
            .args(args)
            .env("AGENT_WORK", tmp.path().join("state"))
            .env_remove("AGENT_WORKER");
        call(command, &repo, "")
    };
    let added = queue(&["add", &head]);
    assert_eq!(added.code, 0, "{}", added.stderr);
    let listed = queue(&["list"]);
    assert_eq!(listed.code, 0, "{}", listed.stderr);
    assert_eq!(listed.stdout, format!("{head}\n"));
    let run = queue(&["run"]);
    assert_eq!(run.code, 2, "{}", run.stderr);
    names_the_file("verify-queue run", &run);
    let dropped = queue(&["drop", &head]);
    assert_eq!(dropped.code, 0, "{}", dropped.stderr);
    assert_eq!(queue(&["list"]).stdout, "");
}

#[test]
fn a_link_that_points_nowhere_is_no_missing_file() {
    for link in [".claude/project.env", ".claude"] {
        let (_tmp, repo) = repo("env-dangling");
        fs::remove_file(repo.join(".claude/project.env")).expect("remove the profile");
        if link == ".claude" {
            fs::remove_dir(repo.join(link)).expect("remove the folder");
        }
        symlink(repo.join("nowhere"), repo.join(link)).expect("link");
        let mut gate = hook("gate-lock");
        gate.arg("true");
        let out = call(gate, &repo, "");
        assert_eq!(out.code, 2, "{link}: {}", out.stderr);
        names_the_file(link, &out);
    }
}

#[test]
fn a_link_through_a_file_is_no_missing_file() {
    let (_tmp, repo) = repo("env-through");
    fs::remove_file(repo.join(".claude/project.env")).expect("remove the profile");
    write(&repo.join("plain"), "");
    symlink(repo.join("plain/x"), repo.join(".claude/project.env")).expect("link");
    let out = call(hook("pre-commit"), &repo, "");
    assert_eq!(out.code, 2, "{}", out.stderr);
    names_the_file("pre-commit", &out);
}

#[test]
fn git_safety_leaves_the_commands_that_repair_the_file() {
    let (_tmp, repo) = repo("env-repair");
    spoil(&repo, Broken::Closed);
    for line in [
        "chmod u+r .claude/project.env",
        "git status",
        "git diff --stat",
        "cat .claude/project.env",
    ] {
        let out = bash(&repo, line);
        assert_eq!(out.code, 0, "{line}: {}", out.stderr);
    }
    let out = bash(&repo, "git checkout -b other");
    assert_eq!(out.code, 2, "{}", out.stderr);
}

#[test]
fn a_stop_hook_says_so_and_does_not_block() {
    for how in BROKEN {
        let (_tmp, repo) = repo("env-stop");
        spoil(&repo, how);
        for name in ["quality-checks", "comment-pruner"] {
            let payload = serde_json::json!({"cwd": repo});
            let out = call(hook(name), &repo, &payload.to_string());
            assert_eq!(out.code, 1, "{how:?} {name}: {}", out.stderr);
            names_the_file(name, &out);
        }
    }
}

#[test]
fn a_worker_is_refused_but_can_still_report() {
    let (tmp, repo) = repo("env-worker");
    spoil(&repo, Broken::Closed);
    let state = tmp.path().join("state");
    let ask = |line: String| {
        let payload = serde_json::json!({
            "session_id": "s",
            "cwd": repo,
            "hook_event_name": "PermissionRequest",
            "tool_name": "Bash",
            "tool_input": {"command": line},
        });
        let mut command = hook("worker-permission");
        command
            .env("AGENT_WORKER", WORKER)
            .env("AGENT_WORK", &state);
        verdict(&call(command, &repo, &payload.to_string()))
    };
    let refused = ask("ls".to_owned());
    assert_eq!(refused.behavior, "deny", "{}", refused.message);
    assert!(
        refused.message.contains("cannot read"),
        "{}",
        refused.message
    );
    let handoff = state.join(format!("handoffs/2026-01-31-{WORKER}.md"));
    let report = ask(format!(
        "echo \"STATUS $(date -u +'%Y-%m-%d %H:%M'): blocked\" >> {}",
        handoff.display()
    ));
    assert_eq!(report.behavior, "allow", "{}", report.message);
}

#[test]
fn the_board_table_says_so_and_goes_on_but_its_records_stop() {
    for how in BROKEN {
        let fixture = LeadRepo::new("env-board");
        write(&fixture.repo.join(".claude/project.env"), PROFILE);
        spoil(&fixture.repo, how);
        fixture.serve(
            &[ready_pr(1, &fixture.head)],
            &head_state("SUCCESS", "no blocking issues", &[]),
        );
        let out = fixture.board(&[]);
        assert_eq!(out.code, 0, "{how:?}: {}", out.stderr);
        assert!(out.stdout.contains("#1 "), "{how:?}: {}", out.stdout);
        names_the_file("board", &out);
        // The branch prefix is unknown, so the workers' window tree is left as it was.
        assert!(!fixture.tmp.path().join("work/board-prs.json").exists());
        let sent = fixture.tmp.path().join("sent").display().to_string();
        for records in [&["--changes"][..], &["--notify", &sent]] {
            let out = fixture.board(records);
            assert_eq!(out.code, 2, "{how:?} {records:?}: {}", out.stdout);
            names_the_file("board", &out);
        }
    }
}

#[test]
fn a_command_that_only_reports_says_so_and_goes_on() {
    let (tmp, repo) = repo("env-reports");
    spoil(&repo, Broken::NotUtf8);
    fs::create_dir(repo.join("logs")).expect("logs");
    let mut retro = hook("cost-retro");
    retro.args(["--dir", "logs"]);
    let out = call(retro, &repo, "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    names_the_file("cost-retro", &out);

    let body = tmp.path().join("pr.md");
    write(&body, "## Merge danger\n");
    let mut check = hook("ready-check");
    check.arg("--body-file").arg(&body);
    let out = call(check, &repo, "");
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert!(
        out.stdout.contains("FAIL body:") && out.stdout.contains("cannot read"),
        "{}",
        out.stdout
    );
}
