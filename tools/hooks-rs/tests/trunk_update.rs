mod common;

use common::{forge_object, git, git_command, git_stdout, hook, run, write, Output, TempDir};
use std::fs;
use std::path::{Path, PathBuf};

/// A checkout `main` on the trunk, at the commit `old`, and origin one commit ahead at `tip`,
/// which edits `a.txt`, adds `b/c.txt` and deletes `d.txt`.
struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    work: PathBuf,
    old: String,
    tip: String,
}

impl Fixture {
    fn new(test: &str) -> Fixture {
        Fixture::with(test, &[], &[])
    }

    /// The same, with more files in the old commit and in the tip.
    fn with(test: &str, in_old: &[(&str, &str)], in_tip: &[(&str, &str)]) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let (main, work, other) = (root.join("main"), root.join("work"), root.join("other"));
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&root, &["init", "-q", "-b", "main", "main"]);
        let url = root.join("origin.git").display().to_string();
        git(&main, &["remote", "add", "origin", &url]);
        write(&main.join(".gitignore"), ".worktrees/\n*.ignored\n");
        write(&main.join("a.txt"), "old\n");
        write(&main.join("d.txt"), "gone\n");
        for (path, text) in in_old {
            match text.strip_prefix("symlink:") {
                Some(target) => std::os::unix::fs::symlink(target, main.join(path)).expect("link"),
                None => write(&main.join(path), text),
            }
        }
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "old"]);
        git(&main, &["push", "-q", "origin", "main"]);
        let old = git_stdout(&main, &["rev-parse", "HEAD"]);
        git(&root, &["clone", "-q", &url, "other"]);
        write(&other.join("a.txt"), "new\n");
        write(&other.join("b/c.txt"), "added\n");
        write(&other.join("b/e.ignored"), "added\n");
        for (path, text) in in_tip {
            // A path that is a link in the clone becomes a file, not a write through the link.
            let _ = fs::remove_file(other.join(path));
            write(&other.join(path), text);
        }
        git(&other, &["rm", "-q", "d.txt"]);
        git(&other, &["add", "-A", "-f"]);
        git(&other, &["commit", "-qm", "tip"]);
        git(&other, &["push", "-q", "origin", "main"]);
        let tip = git_stdout(&other, &["rev-parse", "HEAD"]);
        Fixture {
            tmp,
            main,
            work,
            old,
            tip,
        }
    }

    fn command(&self, dir: &Path) -> std::process::Command {
        let mut command = hook("trunk-update");
        command.current_dir(dir).env("AGENT_WORK", &self.work);
        command
    }

    fn update(&self) -> Output {
        run(&mut self.command(&self.main), "")
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.main.join(path)).unwrap_or_default()
    }

    fn head(&self) -> String {
        git_stdout(&self.main, &["rev-parse", "refs/heads/main"])
    }

    fn status(&self) -> String {
        git_stdout(&self.main, &["status", "--porcelain"])
    }

    /// Assert the run refused for `reason` and moved nothing.
    fn assert_refused(&self, out: &Output, reason: &str) {
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(
            out.stderr.contains(&format!("trunk-update: {reason}")),
            "want {reason:?}: {}",
            out.stderr
        );
        assert_eq!(self.read("a.txt"), "old\n", "a file moved");
        assert!(!self.main.join("b").exists(), "a file was added");
    }
}

#[test]
fn moves_the_files_the_ref_and_the_index_to_the_tip() {
    let fixture = Fixture::new("tu-moves");
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read("a.txt"), "new\n");
    assert_eq!(fixture.read("b/c.txt"), "added\n");
    assert!(!fixture.main.join("d.txt").exists());
    assert_eq!(fixture.head(), fixture.tip);
    assert_eq!(fixture.status(), "");
    // The commit and what it reaches are in the repository.
    git(&fixture.main, &["fsck", "--strict", "--no-dangling"]);
}

#[test]
fn leaves_ignored_files_and_worktrees_alone() {
    let fixture = Fixture::new("tu-ignored");
    write(&fixture.main.join("dep.ignored"), "kept\n");
    write(&fixture.main.join(".worktrees/x/f"), "kept\n");
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read("dep.ignored"), "kept\n");
    assert_eq!(fixture.read(".worktrees/x/f"), "kept\n");
}

#[test]
fn does_nothing_when_the_trunk_is_at_the_tip() {
    let fixture = Fixture::new("tu-current");
    assert_eq!(fixture.update().code, 0);
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), fixture.tip);
}

#[test]
fn a_forged_blob_in_the_shared_store_is_not_checked_out() {
    let fixture = Fixture::new("tu-forged-blob");
    let blob = |text: &str| {
        let file = fixture.tmp.path().join("blob");
        write(&file, text);
        git_stdout(
            &fixture.main,
            &["hash-object", "-w", &file.display().to_string()],
        )
    };
    let (new, planted) = (blob("new\n"), blob("planted\n"));
    // The control: a plain fast-forward reads the shared store and takes the plant.
    git(&fixture.main, &["fetch", "-q", "origin"]);
    forge_object(&fixture.main, &new, &planted);
    let copy = fixture.tmp.path().join("control");
    let status = std::process::Command::new("cp")
        .arg("-R")
        .arg(&fixture.main)
        .arg(&copy)
        .status()
        .expect("copy the checkout");
    assert!(status.success());
    let merged = run(
        git_command(&copy).args(["merge", "--ff-only", "-q", &fixture.tip]),
        "",
    );
    assert_eq!(merged.code, 0, "{}", merged.text());
    assert_eq!(
        fs::read_to_string(copy.join("a.txt")).unwrap_or_default(),
        "planted\n",
        "the plant does not fire"
    );

    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read("a.txt"), "new\n");
    assert_eq!(fixture.head(), fixture.tip);
}

#[test]
fn a_planted_commit_graph_does_not_move_the_files_to_another_tree() {
    let fixture = Fixture::new("tu-forged-graph");
    git(&fixture.main, &["fetch", "-q", "origin"]);
    git(&fixture.main, &["commit-graph", "write", "--reachable"]);
    let graph = fixture.main.join(".git/objects/info/commit-graph");
    let tree =
        |commit: &str| git_stdout(&fixture.main, &["rev-parse", &format!("{commit}^{{tree}}")]);
    common::forge_graph_tree(&graph, &fixture.tip, &tree(&fixture.old));
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read("a.txt"), "new\n");
    assert_eq!(fixture.read("b/c.txt"), "added\n");
    assert_eq!(fixture.head(), fixture.tip);
}

#[test]
fn a_trunk_ref_moved_to_the_tip_without_the_files_is_refused() {
    let fixture = Fixture::new("tu-moved-ref");
    git(&fixture.main, &["fetch", "-q", "origin"]);
    git(
        &fixture.main,
        &["update-ref", "refs/heads/main", &fixture.tip],
    );
    let out = fixture.update();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("trunk-update: "), "{}", out.stderr);
    assert_eq!(fixture.read("a.txt"), "old\n");
    assert!(!fixture.main.join("b").exists());
}

#[test]
fn a_rewritten_shared_index_does_not_hide_an_edit() {
    let fixture = Fixture::new("tu-index");
    write(&fixture.main.join("a.txt"), "mine\n");
    git(&fixture.main, &["update-index", "--skip-worktree", "a.txt"]);
    assert_eq!(fixture.status(), "");
    let out = fixture.update();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("local changes"), "{}", out.stderr);
    assert_eq!(fixture.read("a.txt"), "mine\n");
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn refuses_a_local_edit() {
    let fixture = Fixture::new("tu-edit");
    write(&fixture.main.join("d.txt"), "mine\n");
    let out = fixture.update();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("local changes"), "{}", out.stderr);
    assert_eq!(fixture.read("d.txt"), "mine\n");
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn refuses_an_untracked_file_the_tip_adds() {
    let fixture = Fixture::new("tu-untracked");
    write(&fixture.main.join("b/c.txt"), "mine\n");
    let out = fixture.update();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("would overwrite"), "{}", out.stderr);
    assert_eq!(fixture.read("b/c.txt"), "mine\n");
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn leaves_an_unrelated_untracked_file_alone() {
    let fixture = Fixture::new("tu-unrelated");
    write(&fixture.main.join("notes.txt"), "mine\n");
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read("notes.txt"), "mine\n");
    assert_eq!(fixture.head(), fixture.tip);
}

#[test]
fn writes_the_files_under_the_tips_attributes() {
    let tip_files = [(".gitattributes", "b/c.txt text eol=crlf\n")];
    let fixture = Fixture::with("tu-tip-attr", &[], &tip_files);
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read("b/c.txt"), "added\r\n");
    assert_eq!(fixture.status(), "");
}

#[test]
fn an_untracked_attributes_file_does_not_hide_an_edit() {
    let fixture = Fixture::new("tu-attr-pin");
    git(
        &fixture.main,
        &["config", "filter.hide.clean", "sed s/.*/old/"],
    );
    write(&fixture.main.join(".gitattributes"), "a.txt filter=hide\n");
    write(&fixture.main.join("a.txt"), "mine\n");
    let out = fixture.update();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("local changes"), "{}", out.stderr);
    assert_eq!(fixture.read("a.txt"), "mine\n");
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn compares_through_the_repositorys_clean_filter() {
    let old_files = [(".gitattributes", "a.txt filter=up\n")];
    let fixture = Fixture::with("tu-filter", &old_files, &[]);
    git(
        &fixture.main,
        &["config", "filter.up.clean", "sed s/mine/old/"],
    );
    write(&fixture.main.join("a.txt"), "mine\n");
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), fixture.tip);
}

#[test]
fn refuses_when_a_smudge_filter_applies_to_a_file_the_tip_changes() {
    let old_files = [(".gitattributes", "a.txt filter=lfs\n")];
    let fixture = Fixture::with("tu-smudge", &old_files, &[]);
    git(&fixture.main, &["config", "filter.lfs.smudge", "cat"]);
    let out = fixture.update();
    fixture.assert_refused(&out, "a smudge or process filter applies");
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn refuses_when_a_process_filter_applies_to_a_file_the_tip_changes() {
    let old_files = [(".gitattributes", "a.txt filter=lfs\n")];
    let fixture = Fixture::with("tu-process", &old_files, &[]);
    git(&fixture.main, &["config", "filter.lfs.process", "cat"]);
    let out = fixture.update();
    fixture.assert_refused(&out, "a smudge or process filter applies");
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn refuses_when_the_tips_attributes_name_a_smudge_filter() {
    let tip_files = [(".gitattributes", "b/c.txt filter=lfs\n")];
    let fixture = Fixture::with("tu-smudge-tip", &[], &tip_files);
    git(&fixture.main, &["config", "filter.lfs.smudge", "cat"]);
    let out = fixture.update();
    fixture.assert_refused(&out, "a smudge or process filter applies");
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn refuses_when_the_tip_turns_a_link_into_a_file_a_smudge_filter_names() {
    let old_files = [
        ("ln", "symlink:a.txt"),
        (".gitattributes", "ln filter=lfs\n"),
    ];
    let fixture = Fixture::with("tu-smudge-type", &old_files, &[("ln", "real\n")]);
    git(&fixture.main, &["config", "filter.lfs.smudge", "cat"]);
    let out = fixture.update();
    fixture.assert_refused(&out, "a smudge or process filter applies");
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn a_clean_filter_that_fails_in_the_store_is_named_in_the_refusal() {
    let old_files = [(".gitattributes", "a.txt filter=crypt\n")];
    let fixture = Fixture::with("tu-crypt", &old_files, &[]);
    git(&fixture.main, &["config", "filter.crypt.clean", "false"]);
    git(&fixture.main, &["config", "filter.crypt.required", "true"]);
    let out = fixture.update();
    fixture.assert_refused(&out, "git could not compare the checkout");
    assert!(
        out.stderr.contains("a clean filter applies"),
        "{}",
        out.stderr
    );
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn a_process_filter_that_fails_in_the_store_is_named_in_the_refusal() {
    let old_files = [(".gitattributes", "a.txt filter=crypt\n")];
    let fixture = Fixture::with("tu-crypt-process", &old_files, &[]);
    git(&fixture.main, &["config", "filter.crypt.process", "false"]);
    git(&fixture.main, &["config", "filter.crypt.required", "true"]);
    let out = fixture.update();
    fixture.assert_refused(&out, "git could not compare the checkout");
    assert!(
        out.stderr.contains("a clean filter applies"),
        "{}",
        out.stderr
    );
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn a_smudge_filter_named_only_for_a_file_the_tip_does_not_write_does_not_stop_the_move() {
    let old_files = [
        (".gitattributes", "d.txt filter=lfs\nkeep.txt filter=lfs\n"),
        ("keep.txt", "x\n"),
    ];
    let fixture = Fixture::with("tu-smudge-untouched", &old_files, &[]);
    git(&fixture.main, &["config", "filter.lfs.smudge", "cat"]);
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), fixture.tip);
}

#[test]
fn a_smudge_filter_no_attribute_names_does_not_stop_the_move() {
    let fixture = Fixture::new("tu-smudge-unused");
    git(&fixture.main, &["config", "filter.lfs.smudge", "cat"]);
    git(&fixture.main, &["config", "filter.lfs.process", "cat"]);
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), fixture.tip);
    // Already at the tip: still no refusal.
    let again = fixture.update();
    assert_eq!(again.code, 0, "{}", again.text());
    assert!(again.stdout.contains("is at"), "{}", again.text());
}

#[test]
fn a_ref_that_cannot_move_after_the_files_exits_one() {
    let fixture = Fixture::new("tu-partial");
    write(&fixture.main.join(".git/refs/heads/main.lock"), "");
    let out = fixture.update();
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr.contains("failed after the checks"),
        "{}",
        out.stderr
    );
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn leaves_a_file_the_repository_excludes_alone() {
    let fixture = Fixture::new("tu-exclude");
    write(&fixture.main.join(".git/info/exclude"), "scratch.txt\n");
    write(&fixture.main.join("scratch.txt"), "kept\n");
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read("scratch.txt"), "kept\n");
    assert_eq!(fixture.head(), fixture.tip);
}

#[test]
fn leaves_an_ignored_file_with_a_non_ascii_name_alone() {
    let fixture = Fixture::new("tu-unicode");
    write(&fixture.main.join("dépôt.ignored"), "kept\n");
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read("dépôt.ignored"), "kept\n");
}

#[test]
fn reads_a_file_through_the_repositorys_line_ending_setting() {
    let fixture = Fixture::new("tu-crlf");
    git(&fixture.main, &["config", "core.autocrlf", "true"]);
    write(&fixture.main.join("a.txt"), "old\r\n");
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), fixture.tip);
}

#[test]
fn refuses_an_ignored_file_the_tip_would_overwrite() {
    let fixture = Fixture::new("tu-ignored-way");
    write(&fixture.main.join("b/e.ignored"), "mine\n");
    let out = fixture.update();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("would overwrite"), "{}", out.stderr);
    assert_eq!(fixture.read("b/e.ignored"), "mine\n");
    assert_eq!(fixture.head(), fixture.old);
}

#[test]
fn refuses_off_the_trunk() {
    let fixture = Fixture::new("tu-branch");
    git(&fixture.main, &["checkout", "-q", "-b", "other"]);
    let out = fixture.update();
    fixture.assert_refused(&out, "not on main");
}

#[test]
fn refuses_a_trunk_that_is_not_an_ancestor_of_the_tip() {
    let fixture = Fixture::new("tu-diverged");
    write(&fixture.main.join("local.txt"), "x\n");
    git(&fixture.main, &["add", "-A"]);
    git(&fixture.main, &["commit", "-qm", "local"]);
    let out = fixture.update();
    fixture.assert_refused(&out, "not a fast-forward");
}

#[test]
fn refuses_in_a_worker_session() {
    let fixture = Fixture::new("tu-worker");
    let out = run(
        fixture.command(&fixture.main).env("AGENT_WORKER", "w-1"),
        "",
    );
    fixture.assert_refused(&out, "run it as the lead");
}

#[test]
fn refuses_inside_a_worktree() {
    let fixture = Fixture::new("tu-inside");
    git(
        &fixture.main,
        &["worktree", "add", "-q", "-b", "feature/x", ".worktrees/x"],
    );
    let out = run(&mut fixture.command(&fixture.main.join(".worktrees/x")), "");
    fixture.assert_refused(&out, "run it from the main checkout");
}

#[test]
fn takes_the_tip_from_origin_though_the_tracking_ref_names_another() {
    let fixture = Fixture::new("tu-tracking");
    git(&fixture.main, &["fetch", "-q", "origin"]);
    git(
        &fixture.main,
        &["update-ref", "refs/remotes/origin/main", &fixture.old],
    );
    let out = fixture.update();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), fixture.tip);
}
