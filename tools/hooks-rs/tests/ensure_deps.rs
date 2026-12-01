mod common;

use common::{executable, git, hook, path_with, run, write, Output, TempDir};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

const INSTALL: &str = "mkdir -p node_modules && echo installed >node_modules/pkg && echo \"install ${GIT_INDEX_FILE-clean}\" >>\"$LOG\"";
const STUB: &str = "#!/bin/sh\necho \"$1\" >>\"$LOG\"\n";

fn profile() -> String {
    format!(
        "SOURCE_EXTENSIONS=ts\nLINT_CMD='stub lint'\nDEPS_LOCKFILES=lock\nDEPS_DIRS=node_modules\nINSTALL_CMD='{INSTALL}'\n"
    )
}

/// Whether the scratch filesystem clones: APFS on macOS; on Linux only btrfs, XFS and the like.
fn clones(dir: &Path) -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    write(&dir.join("probe"), "x\n");
    Command::new("cp")
        .args(["--reflink=always", "probe", "probe-copy"])
        .current_dir(dir)
        .output()
        .is_ok_and(|out| out.status.success())
}

struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    wt: PathBuf,
}

impl Fixture {
    /// Build a main checkout with installed dependencies and a worktree of it with none.
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the scratch dir");
        executable(&root.join("bin/stub"), STUB);
        let main = root.join("main");
        git(&root, &["init", "-q", "-b", "main", "main"]);
        write(&main.join(".gitignore"), "node_modules/\n.worktrees/\n");
        write(&main.join(".claude/project.env"), &profile());
        write(&main.join("lock"), "v1\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "init"]);
        write(&main.join("node_modules/pkg"), "main\n");
        git(
            &main,
            &["worktree", "add", "-q", "-b", "feature/x", ".worktrees/x"],
        );
        let wt = main.join(".worktrees/x");
        Fixture { tmp, main, wt }
    }

    fn call(&self, dir: &Path, args: &[&str]) -> Output {
        let root = self.tmp.path().canonicalize().expect("the scratch dir");
        let mut command = hook(args[0]);
        command
            .args(&args[1..])
            .current_dir(dir)
            .env("PATH", path_with(&[&root.join("bin")]))
            .env("LOG", root.join("log"));
        run(&mut command, "")
    }

    fn ensure(&self, dir: &Path) -> Output {
        self.call(dir, &["ensure-deps"])
    }

    fn green(&self, dir: &Path) {
        let out = self.ensure(dir);
        assert_eq!(out.code, 0, "{}", out.text());
    }

    /// The commands the install and the stub ran, in order.
    fn log(&self) -> String {
        fs::read_to_string(self.tmp.path().join("log")).unwrap_or_default()
    }

    fn clear_log(&self) {
        let _ = fs::remove_file(self.tmp.path().join("log"));
    }

    /// What a match leaves in the worktree: main's file where the filesystem clones.
    fn matched(&self) -> &'static str {
        if clones(self.tmp.path()) {
            "main\n"
        } else {
            "installed\n"
        }
    }
}

fn pkg(dir: &Path) -> String {
    fs::read_to_string(dir.join("node_modules/pkg")).unwrap_or_default()
}

fn refused(out: &Output, why: &str) {
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains(why), "{}", out.text());
}

#[test]
fn a_matching_lockfile_clones_the_main_checkouts_folders() {
    let fixture = Fixture::new("deps-clone");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), fixture.matched());
    assert_eq!(fixture.log().is_empty(), clones(fixture.tmp.path()));
    write(&fixture.wt.join("node_modules/pkg"), "edited\n");
    assert_eq!(pkg(&fixture.main), "main\n");
}

#[test]
fn a_second_run_with_nothing_changed_does_nothing() {
    let fixture = Fixture::new("deps-noop");
    fixture.green(&fixture.wt);
    write(&fixture.wt.join("node_modules/pkg"), "edited\n");
    fixture.clear_log();
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), "edited\n");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_removed_folder_comes_back() {
    let fixture = Fixture::new("deps-removed");
    fixture.green(&fixture.wt);
    fs::remove_dir_all(fixture.wt.join("node_modules")).expect("remove the folder");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), fixture.matched());
}

#[test]
fn a_mismatch_in_the_main_checkout_installs() {
    let fixture = Fixture::new("deps-main");
    fixture.green(&fixture.main);
    assert_eq!(pkg(&fixture.main), "installed\n");
    write(&fixture.main.join("lock"), "v2\n");
    fixture.clear_log();
    fixture.green(&fixture.main);
    assert_eq!(fixture.log(), "install clean\n");
}

#[test]
fn a_differing_lockfile_in_a_worktree_is_never_installed_unasked() {
    let fixture = Fixture::new("deps-unread");
    fixture.green(&fixture.wt);
    write(&fixture.wt.join("lock"), "v2\n");
    fixture.clear_log();
    for command in ["ensure-deps", "verify"] {
        git(&fixture.wt, &["commit", "-qam", "lock", "--allow-empty"]);
        let out = fixture.call(&fixture.wt, &[command]);
        refused(&out, "ensure-deps --install");
        assert!(out.stderr.contains(INSTALL), "{}", out.text());
        assert!(out.stderr.contains("lock"), "{}", out.text());
        assert_eq!(fixture.log(), "", "{command}");
    }
}

#[test]
fn the_install_flag_installs_a_differing_lockfile_and_the_next_gate_passes() {
    let fixture = Fixture::new("deps-flag");
    write(&fixture.wt.join("lock"), "v2\n");
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(pkg(&fixture.wt), "installed\n");
    fixture.clear_log();
    fixture.green(&fixture.wt);
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_linked_lockfile_in_a_worktree_is_not_a_match() {
    let fixture = Fixture::new("deps-linked-lock");
    fs::remove_file(fixture.wt.join("lock")).expect("remove the lockfile");
    symlink(fixture.main.join("lock"), fixture.wt.join("lock")).expect("link");
    refused(&fixture.ensure(&fixture.wt), "ensure-deps --install");
}

#[test]
fn a_worktree_that_changes_the_keys_is_not_a_match() {
    let fixture = Fixture::new("deps-keys");
    for (key, value) in [
        ("echo installed", "echo other"),
        ("DEPS_LOCKFILES=lock", "DEPS_LOCKFILES=.gitignore"),
    ] {
        let text = profile().replace(key, value);
        write(&fixture.wt.join(".claude/project.env"), &text);
        refused(&fixture.ensure(&fixture.wt), "ensure-deps --install");
    }
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_changed_dependency_key_alone_installs_again() {
    let fixture = Fixture::new("deps-key-change");
    fixture.green(&fixture.main);
    write(&fixture.main.join("other-lock"), "v1\n");
    let mut text = profile();
    for (from, to) in [
        (
            "DEPS_DIRS=node_modules",
            "DEPS_DIRS='node_modules web/node_modules'",
        ),
        ("DEPS_LOCKFILES=lock", "DEPS_LOCKFILES='lock other-lock'"),
    ] {
        text = text.replace(from, to);
        write(&fixture.main.join(".claude/project.env"), &text);
        fixture.clear_log();
        fixture.green(&fixture.main);
        assert_eq!(fixture.log(), "install clean\n", "{to}");
    }
}

#[test]
fn a_failed_install_runs_again_and_leaves_main_uncloned() {
    let fixture = Fixture::new("deps-failed");
    let broken = profile().replace(INSTALL, "echo tried >>\"$LOG\"; false");
    write(&fixture.main.join(".claude/project.env"), &broken);
    write(&fixture.wt.join(".claude/project.env"), &broken);
    for _ in 0..2 {
        refused(&fixture.ensure(&fixture.main), "INSTALL_CMD failed");
    }
    refused(&fixture.ensure(&fixture.wt), "INSTALL_CMD failed");
    assert_eq!(fixture.log(), "tried\ntried\ntried\n");
    assert!(!fixture.wt.join("node_modules").exists());
}

#[test]
fn a_virtualenv_is_installed_not_cloned() {
    let fixture = Fixture::new("deps-venv");
    write(&fixture.main.join("node_modules/pyvenv.cfg"), "home = /x\n");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), "installed\n");
}

#[test]
fn a_main_checkout_whose_folders_are_behind_its_lockfile_is_not_cloned() {
    let fixture = Fixture::new("deps-stale-main");
    fixture.green(&fixture.main);
    write(&fixture.main.join("node_modules/pkg"), "old\n");
    write(&fixture.main.join("lock"), "v2\n");
    write(&fixture.wt.join("lock"), "v2\n");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), "installed\n");
}

#[test]
fn a_main_checkout_without_the_folder_installs() {
    let fixture = Fixture::new("deps-bare-main");
    fs::remove_dir_all(fixture.main.join("node_modules")).expect("remove the folder");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), "installed\n");
}

#[test]
fn unset_keys_do_nothing() {
    let fixture = Fixture::new("deps-unset");
    write(
        &fixture.wt.join(".claude/project.env"),
        "DEPS_DIRS=node_modules\nINSTALL_CMD='touch installed'\n",
    );
    fixture.green(&fixture.wt);
    assert!(!fixture.wt.join("installed").exists());
    assert!(!fixture.wt.join("node_modules").exists());
}

fn with_dirs(fixture: &Fixture, dirs: &str) -> Output {
    let text = profile().replace("DEPS_DIRS=node_modules", &format!("DEPS_DIRS={dirs}"));
    write(&fixture.wt.join(".claude/project.env"), &text);
    fixture.ensure(&fixture.wt)
}

#[test]
fn refuses_a_folder_it_could_not_safely_replace() {
    let fixture = Fixture::new("deps-unsafe");
    for dirs in ["../x", "/tmp/x", "."] {
        refused(&with_dirs(&fixture, dirs), "DEPS_DIRS");
    }
    refused(&with_dirs(&fixture, ".claude"), "DEPS_DIRS");
    refused(&with_dirs(&fixture, "unignored"), "DEPS_DIRS");

    let outside = fixture.tmp.path().join("outside");
    write(&outside.join("node_modules/keep"), "keep\n");
    symlink(&outside, fixture.wt.join("linked")).expect("link a parent");
    refused(&with_dirs(&fixture, "linked/node_modules"), "DEPS_DIRS");
    symlink(
        outside.join("node_modules"),
        fixture.wt.join("node_modules"),
    )
    .expect("link");
    refused(&with_dirs(&fixture, "node_modules"), "DEPS_DIRS");

    assert!(outside.join("node_modules/keep").is_file());
    assert_eq!(fixture.log(), "");
}

#[test]
fn the_install_runs_without_the_git_hooks_variables() {
    let fixture = Fixture::new("deps-env");
    let root = fixture.tmp.path().canonicalize().expect("the scratch dir");
    let mut command = hook("ensure-deps");
    command
        .current_dir(&fixture.main)
        .env("LOG", root.join("log"))
        .env("GIT_INDEX_FILE", fixture.main.join(".git/index"));
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "install clean\n");
}

#[test]
fn verify_ensures_dependencies_before_it_lints() {
    let fixture = Fixture::new("deps-verify");
    write(&fixture.main.join("a.ts"), "let a\n");
    git(&fixture.main, &["add", "a.ts"]);
    git(&fixture.main, &["commit", "-qm", "a"]);
    let out = fixture.call(&fixture.main, &["verify"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "install clean\nlint\n");
}

#[test]
fn verify_names_an_install_that_changed_the_tree() {
    let fixture = Fixture::new("deps-dirtied");
    let text = profile().replace(INSTALL, "echo v2 >lock");
    write(&fixture.main.join(".claude/project.env"), &text);
    git(&fixture.main, &["commit", "-qam", "profile"]);
    refused(&fixture.call(&fixture.main, &["verify"]), "INSTALL_CMD");
}

#[test]
fn pre_commit_ensures_dependencies_only_when_it_lints() {
    let fixture = Fixture::new("deps-pre-commit");
    write(&fixture.main.join("d.md"), "d\n");
    git(&fixture.main, &["add", "d.md"]);
    let out = fixture.call(&fixture.main, &["pre-commit"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "");

    write(&fixture.main.join("a.ts"), "let a\n");
    git(&fixture.main, &["add", "a.ts"]);
    let out = fixture.call(&fixture.main, &["pre-commit"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "install clean\nlint\n");
}

#[test]
fn the_stop_hook_clones_before_it_lints() {
    let fixture = Fixture::new("deps-stop-clone");
    write(&fixture.wt.join("a.ts"), "let a\n");
    let out = fixture.call(&fixture.wt, &["quality-checks"]);
    if clones(fixture.tmp.path()) {
        assert_eq!(out.code, 0, "{}", out.text());
        assert_eq!(pkg(&fixture.wt), "main\n");
        assert_eq!(fixture.log(), "lint\n");
    } else {
        refused(&out, "ensure-deps");
        assert_eq!(fixture.log(), "");
    }
}

#[test]
fn the_stop_hook_never_installs_and_skips_lint_instead() {
    let fixture = Fixture::new("deps-stop-install");
    write(&fixture.main.join("a.ts"), "let a\n");
    refused(
        &fixture.call(&fixture.main, &["quality-checks"]),
        "ensure-deps",
    );
    assert_eq!(fixture.log(), "");
}
