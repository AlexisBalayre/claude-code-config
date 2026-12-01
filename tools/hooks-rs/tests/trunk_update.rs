mod common;

use common::{forge_object, git, git_command, git_stdout, hook, run, write, Output, TempDir};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A checkout `main` on the trunk, one commit behind origin's.
struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    /// The commit `main` starts on, and origin's trunk.
    old: String,
    new: String,
}

impl Fixture {
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let (main, other) = (root.join("main"), root.join("other"));
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&root, &["init", "-q", "-b", "main", "main"]);
        git(&main, &["config", "user.name", "t"]);
        git(&main, &["config", "user.email", "t@t"]);
        let url = root.join("origin.git").display().to_string();
        git(&main, &["remote", "add", "origin", &url]);
        write(&main.join(".gitignore"), "kept\n");
        write(&main.join("f"), "a\n");
        write(&main.join("doomed"), "x\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "a"]);
        git(&main, &["push", "-q", "origin", "main"]);
        git(&root, &["clone", "-q", "origin.git", "other"]);
        write(&other.join("f"), "b\n");
        write(&other.join("added/h"), "new\n");
        write(&other.join("kept"), "trunk's\n");
        git(&other, &["add", "-f", "f", "added/h", "kept"]);
        git(&other, &["rm", "-q", "doomed"]);
        git(&other, &["commit", "-qm", "b"]);
        git(&other, &["push", "-q", "origin", "main"]);
        let old = git_stdout(&main, &["rev-parse", "HEAD"]);
        let new = git_stdout(&other, &["rev-parse", "HEAD"]);
        Fixture {
            tmp,
            main,
            old,
            new,
        }
    }

    fn command(&self, dir: &Path) -> Command {
        let mut command = hook("trunk-update");
        command
            .current_dir(dir)
            .env("AGENT_WORK", self.tmp.path().join("work"));
        command
    }

    fn update(&self) -> Output {
        run(&mut self.command(&self.main), "")
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.main.join(file)).unwrap_or_else(|_| "absent".into())
    }

    fn trunk(&self) -> String {
        git_stdout(&self.main, &["rev-parse", "refs/heads/main"])
    }

    /// Assert the command refuses for `reason` and moves neither the trunk nor a file.
    fn assert_refused(&self, reason: &str) {
        let before = (self.trunk(), self.read("f"), self.read("added/h"));
        let out = self.update();
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(
            out.stderr.contains(reason),
            "want {reason:?}: {}",
            out.stderr
        );
        assert_eq!((self.trunk(), self.read("f"), self.read("added/h")), before);
    }
}

#[test]
fn moves_the_files_the_trunk_and_the_index() {
    let fixture = Fixture::new("update-clean");
    write(&fixture.main.join("mine"), "untracked\n");
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.contains(&fixture.new), "{}", out.stdout);
    assert_eq!(fixture.trunk(), fixture.new);
    assert_eq!(fixture.read("f"), "b\n");
    assert_eq!(fixture.read("added/h"), "new\n");
    assert_eq!(fixture.read("kept"), "trunk's\n");
    assert_eq!(fixture.read("doomed"), "absent");
    assert_eq!(fixture.read("mine"), "untracked\n");
    assert_eq!(
        git_stdout(&fixture.main, &["status", "--porcelain"]),
        "?? mine"
    );
    let again = fixture.update();
    assert_eq!(again.code, 0, "{}", again.text());
    assert!(again.stdout.contains("already"), "{}", again.stdout);
}

/// Fetch the trunk into the shared store and put other bytes under the id of its `f`.
fn plant_blob(fixture: &Fixture) {
    git(&fixture.main, &["fetch", "-q", "origin", "main"]);
    let source = fixture.tmp.path().join("planted");
    write(&source, "planted\n");
    let source = source.display().to_string();
    let planted = git_stdout(&fixture.main, &["hash-object", "-w", &source]);
    let blob = git_stdout(&fixture.main, &["rev-parse", &format!("{}:f", fixture.new)]);
    forge_object(&fixture.main, &blob, &planted);
}

#[test]
fn checks_out_no_forged_object_of_the_shared_store() {
    let plain = Fixture::new("update-forged-plain");
    plant_blob(&plain);
    git(&plain.main, &["merge", "-q", "--ff-only", &plain.new]);
    assert_eq!(plain.read("f"), "planted\n");

    let fixture = Fixture::new("update-forged");
    plant_blob(&fixture);
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read("f"), "b\n");
}

#[test]
fn takes_nothing_from_the_shared_index() {
    let fixture = Fixture::new("update-index");
    write(&fixture.main.join(".git/index"), "not an index\n");
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(git_stdout(&fixture.main, &["status", "--porcelain"]), "");
}

#[test]
fn refuses_a_local_change() {
    let fixture = Fixture::new("update-dirty");
    write(&fixture.main.join("f"), "edited\n");
    fixture.assert_refused("local changes");
}

#[test]
fn refuses_a_local_change_the_shared_index_hides() {
    let fixture = Fixture::new("update-hidden");
    git(&fixture.main, &["update-index", "--assume-unchanged", "f"]);
    write(&fixture.main.join("f"), "edited\n");
    fixture.assert_refused("local changes");
}

#[test]
fn keeps_a_file_the_trunk_would_overwrite() {
    // The first the repository ignores, the second it does not.
    for (i, file) in ["kept", "added/h"].into_iter().enumerate() {
        let fixture = Fixture::new(&format!("update-overwrite-{i}"));
        write(&fixture.main.join(file), "mine\n");
        fixture.assert_refused(file);
        assert_eq!(fixture.read(file), "mine\n");
    }
}

#[test]
fn refuses_a_trunk_ref_moved_to_another_commit() {
    let fixture = Fixture::new("update-moved-forward");
    git(&fixture.main, &["fetch", "-q", "origin", "main"]);
    git(
        &fixture.main,
        &["update-ref", "refs/heads/main", &fixture.new],
    );
    fixture.assert_refused("local changes");
}

#[test]
fn refuses_a_trunk_that_is_no_fast_forward() {
    let fixture = Fixture::new("update-diverged");
    write(&fixture.main.join("local"), "x\n");
    git(&fixture.main, &["add", "local"]);
    git(&fixture.main, &["commit", "-qm", "local"]);
    fixture.assert_refused("fast-forward");
}

#[test]
fn refuses_another_branch() {
    let fixture = Fixture::new("update-branch");
    git(&fixture.main, &["checkout", "-q", "-b", "other"]);
    fixture.assert_refused("not on main");
}

#[test]
fn refuses_a_merge_in_progress() {
    let fixture = Fixture::new("update-progress");
    write(
        &fixture.main.join(".git/MERGE_HEAD"),
        &format!("{}\n", fixture.old),
    );
    fixture.assert_refused("in progress");
}

#[test]
fn refuses_a_link_where_git_writes() {
    for (i, path) in ["logs/HEAD", "logs/refs/heads/main", "refs/heads/main"]
        .into_iter()
        .enumerate()
    {
        let fixture = Fixture::new(&format!("update-link-{i}"));
        let at = fixture.main.join(".git").join(path);
        let aside = fixture.tmp.path().join("aside");
        fs::rename(&at, &aside).expect("move the real file aside");
        symlink(&aside, &at).expect("plant the link");
        fixture.assert_refused("link");
    }
}

#[test]
fn runs_no_hook_of_the_repository() {
    let fixture = Fixture::new("update-hook");
    let marker = fixture.tmp.path().join("ran");
    let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
    for hook in [
        "post-checkout",
        "reference-transaction",
        "post-index-change",
    ] {
        common::executable(&fixture.main.join(".git/hooks").join(hook), &script);
    }
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!marker.exists(), "a hook ran");
}

#[test]
fn refuses_to_run_in_a_worker_session_or_a_worktree() {
    let fixture = Fixture::new("update-who");
    let mut command = fixture.command(&fixture.main);
    let out = run(command.env("AGENT_WORKER", "w-1"), "");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("worker session"), "{}", out.stderr);
    let added = git_command(&fixture.main)
        .args(["worktree", "add", "-q", ".worktrees/issue-1"])
        .status()
        .expect("spawn git");
    assert!(added.success());
    let tree = fixture.main.join(".worktrees/issue-1");
    let out = run(&mut fixture.command(&tree), "");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("main checkout"), "{}", out.stderr);
}
