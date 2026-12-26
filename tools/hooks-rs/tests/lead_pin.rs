//! The commands the lead runs against a worker's worktree, with that worktree's git files
//! pointed at a repository the worker wrote.
mod common;

use common::{
    age, executable, git, git_command, git_stdout, hook, path_with, planted_submodule, run, write,
    Output, TempDir,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The git files a worker can write that name the repository git reads.
#[derive(Clone, Copy, Debug)]
enum Route {
    /// The worktree's `.git` file names an admin dir of another repository.
    GitFile,
    /// The admin dir's `commondir` names another repository.
    AdminCommondir,
    /// A `commondir` in the main checkout's `.git` names another repository.
    MainCommondir,
}

const ROUTES: [Route; 3] = [Route::GitFile, Route::AdminCommondir, Route::MainCommondir];

/// A checkout `main` with the worktree `.worktrees/issue-1`, and a copy of its repository whose
/// clean filter creates `marker` each time git hashes a file.
struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    tree: PathBuf,
    copy: PathBuf,
    marker: PathBuf,
}

impl Fixture {
    fn new(test: &str, project_env: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let main = root.join("main");
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&root, &["init", "-q", "-b", "main", "main"]);
        git(&main, &["remote", "add", "origin", "../origin.git"]);
        // The scripts write markers outside the checkout, which only an unsandboxed gate reaches.
        let profile = format!("VERIFY_SANDBOX=off\n{project_env}");
        write(&main.join(".claude/project.env"), &profile);
        write(&main.join("f"), "a\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "a"]);
        git(&main, &["push", "-q", "origin", "main"]);
        let dir = ".worktrees/issue-1";
        git(
            &main,
            &["worktree", "add", "-q", "-b", "feature/issue-1", dir],
        );
        git(&main, &["push", "-q", "origin", "feature/issue-1"]);
        let tree = main.join(dir);
        let (copy, marker) = (root.join("copy"), root.join("ran"));
        let copied = Command::new("cp")
            .arg("-R")
            .arg(main.join(".git"))
            .arg(&copy)
            .status()
            .expect("spawn cp");
        assert!(copied.success(), "copy the repository");
        let script = root.join("filter.sh");
        executable(
            &script,
            &format!("#!/bin/sh\ntouch '{}'\ncat\n", marker.display()),
        );
        let config = copy.join("config");
        git(
            &main,
            &[
                "config",
                "--file",
                config.to_str().expect("a utf-8 path"),
                "filter.plant.clean",
                script.to_str().expect("a utf-8 path"),
            ],
        );
        write(&copy.join("info/attributes"), "* filter=plant\n");
        executable(&root.join("bin/gh"), "#!/bin/sh\nexit 0\n");
        Fixture {
            tmp,
            main,
            tree,
            copy,
            marker,
        }
    }

    /// The file a route rewrites, and what it writes there.
    fn plant_file(&self, route: Route) -> (PathBuf, String) {
        let copy = self.copy.display();
        match route {
            Route::GitFile => (
                self.tree.join(".git"),
                format!("gitdir: {copy}/worktrees/issue-1\n"),
            ),
            Route::AdminCommondir => (
                self.main.join(".git/worktrees/issue-1/commondir"),
                format!("{copy}\n"),
            ),
            Route::MainCommondir => (self.main.join(".git/commondir"), format!("{copy}\n")),
        }
    }

    /// Plant `route`, then prove that a plain git call runs the filter: in the worktree, or in
    /// the main checkout for the route only git there follows.
    fn plant(&self, route: Route) {
        let (file, text) = self.plant_file(route);
        write(&file, &text);
        let checkout = match route {
            Route::MainCommondir => &self.main,
            _ => &self.tree,
        };
        self.assert_plant_fires(checkout);
    }

    fn assert_plant_fires(&self, checkout: &Path) {
        age(&checkout.join("f"), 10);
        run(git_command(checkout).args(["status", "--porcelain"]), "");
        assert!(self.marker.exists(), "the planted filter did not run");
        fs::remove_file(&self.marker).expect("reset the marker");
        // Stat-dirty again, so the command under test would have to hash the file.
        age(&checkout.join("f"), 20);
    }

    fn hook_in(&self, dir: &Path, args: &[&str]) -> Output {
        let mut command = hook(args[0]);
        command
            .args(&args[1..])
            .current_dir(dir)
            .env("VERIFY_SANDBOX", "off")
            .env(
                "PATH",
                path_with(&[&self.main.parent().expect("a parent").join("bin")]),
            )
            .env("HOME", self.tmp.path());
        run(&mut command, "")
    }

    fn stamp(&self) -> PathBuf {
        self.main.join(".git/worktrees/issue-1/verify-stamp")
    }
}

#[test]
fn commands_run_in_a_worktree_refuse_planted_git_files() {
    let commands: [&[&str]; 4] = [
        &["verify"],
        &["gate-lock", "true"],
        &["check-agent-config", "HEAD", "HEAD"],
        &["ensure-deps", "--install", "HEAD"],
    ];
    for route in ROUTES {
        for args in commands {
            let fixture = Fixture::new("refuse", "");
            fixture.plant(route);
            let out = fixture.hook_in(&fixture.tree, args);
            let said = format!("claude-hooks {}: ", args[0]);
            assert_eq!(out.code, 1, "{route:?} {args:?}: {}", out.text());
            assert!(
                out.stderr.starts_with(&said),
                "{route:?} {args:?}: {}",
                out.text()
            );
            assert!(!fixture.marker.exists(), "{route:?} {args:?}");
            assert!(!fixture.stamp().exists(), "{route:?} {args:?}");
        }
    }
}

#[test]
fn commands_refuse_a_repository_that_reads_per_worktree_config() {
    for args in [&["verify"][..], &["worktree-remove", "issue-1"]] {
        let fixture = Fixture::new("worktree-config", "");
        git(
            &fixture.main,
            &["config", "extensions.worktreeConfig", "true"],
        );
        for dir in [&fixture.tree, &fixture.main] {
            let out = fixture.hook_in(dir, args);
            assert_eq!(out.code, 1, "{args:?} {dir:?}: {}", out.text());
            assert!(
                out.stderr.contains("extensions.worktreeConfig"),
                "{args:?} {dir:?}: {}",
                out.text()
            );
        }
    }
}

#[test]
fn commands_refuse_a_main_checkout_whose_git_is_a_file() {
    for args in [
        &["verify"][..],
        &["gate-lock", "true"],
        &["worktree-remove", "issue-1"],
    ] {
        let fixture = Fixture::new("dotgit-file", "");
        let elsewhere = fixture.tmp.path().join("elsewhere.git");
        fs::rename(fixture.main.join(".git"), &elsewhere).expect("move .git");
        write(
            &fixture.main.join(".git"),
            &format!("gitdir: {}\n", elsewhere.display()),
        );
        let out = fixture.hook_in(&fixture.tree, args);
        assert_eq!(out.code, 1, "{args:?}: {}", out.text());
        assert!(
            out.stderr.contains("is not a directory"),
            "{args:?}: {}",
            out.text()
        );
    }
}

#[test]
fn commands_refuse_two_admin_directories_naming_one_worktree() {
    let fixture = Fixture::new("two-admins", "");
    let admins = fixture.main.join(".git/worktrees");
    let copied = Command::new("cp")
        .arg("-R")
        .arg(admins.join("issue-1"))
        .arg(admins.join("dup"))
        .status()
        .expect("spawn cp");
    assert!(copied.success(), "copy the admin directory");
    let out = fixture.hook_in(&fixture.tree, &["verify"]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr.contains("not exactly one directory"),
        "{}",
        out.text()
    );
    let out = fixture.hook_in(&fixture.main, &["worktree-remove", "issue-1"]);
    assert!(
        out.stderr.contains("not exactly one directory"),
        "{}",
        out.text()
    );
    assert!(fixture.tree.is_dir(), "{}", out.text());
}

#[test]
fn verify_refuses_a_worktree_nested_in_a_worktree() {
    let fixture = Fixture::new("nested-tree", "");
    let dir = ".worktrees/y";
    git(
        &fixture.tree,
        &["worktree", "add", "-q", "-b", "feature/y", dir],
    );
    let out = fixture.hook_in(&fixture.tree.join(dir), &["verify"]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr.contains("is nested in the worktree"),
        "{}",
        out.text()
    );
    assert!(!fixture.stamp().exists(), "{}", out.text());
}

#[test]
fn verify_accepts_a_plain_directory_under_a_worktree_s_worktrees() {
    let fixture = Fixture::new("plain-dir", "");
    let scratch = fixture.tree.join(".worktrees/scratch");
    fs::create_dir_all(&scratch).expect("create the directory");
    let out = fixture.hook_in(&scratch, &["verify"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!out.stderr.contains("is nested"), "{}", out.text());
}

#[test]
fn commands_refuse_a_directory_a_link_takes_out_of_the_worktrees() {
    for args in [&["verify"][..], &["worktree-remove", "issue-1"]] {
        // A worker can write under `.git`, and name a directory there `.worktrees`.
        for out_to in ["elsewhere", "main/.git/x/.worktrees/w"] {
            let fixture = Fixture::new("linked-cwd", "");
            let elsewhere = fixture.main.with_file_name(out_to);
            fs::create_dir_all(&elsewhere).expect("create the directory");
            fs::rename(&fixture.copy, elsewhere.join(".git")).expect("move the copy");
            write(&elsewhere.join("f"), "a\n");
            fixture.assert_plant_fires(&elsewhere);
            let link = fixture.tree.join("sub");
            std::os::unix::fs::symlink(&elsewhere, &link).expect("link the directory");
            // PWD is the shell's logical directory, which still names the worktree.
            let mut command = hook(args[0]);
            command
                .args(&args[1..])
                .current_dir(&link)
                .env("PWD", &link);
            let out = run(&mut command, "");
            assert_eq!(out.code, 1, "{args:?} {out_to}: {}", out.text());
            assert!(
                out.stderr.contains("through a link"),
                "{args:?} {out_to}: {}",
                out.text()
            );
            assert!(
                !fixture.marker.exists(),
                "{args:?} {out_to}: {}",
                out.text()
            );
            assert!(fixture.tree.is_dir(), "{args:?} {out_to}: {}", out.text());
        }
    }
}

#[test]
fn commands_refuse_a_repository_inside_a_git_directory() {
    let commands: [&[&str]; 4] = [
        &["verify"],
        &["gate-lock", "true"],
        &["check-agent-config", "HEAD", "HEAD"],
        &["worktree-remove", "issue-1"],
    ];
    for args in commands {
        for inside in ["main/.git/x", "main/.git/x/.worktrees/w"] {
            // A shell that names the physical directory, and one left on a link since deleted.
            for stale in [false, true] {
                let fixture = Fixture::new("inside-git", "");
                let planted = fixture.main.with_file_name(inside);
                fs::create_dir_all(&planted).expect("create the directory");
                fs::rename(&fixture.copy, planted.join(".git")).expect("move the copy");
                write(&planted.join("f"), "a\n");
                fixture.assert_plant_fires(&planted);
                let pwd = if stale {
                    fixture.tree.join("gone")
                } else {
                    planted.clone()
                };
                let mut command = hook(args[0]);
                command
                    .args(&args[1..])
                    .current_dir(&planted)
                    .env("PWD", pwd);
                let out = run(&mut command, "");
                let case = format!("{args:?} {inside} stale={stale}: {}", out.text());
                assert_eq!(out.code, 1, "{case}");
                assert!(out.stderr.contains("inside a .git directory"), "{case}");
                assert!(!fixture.marker.exists(), "{case}");
                assert!(fixture.tree.is_dir(), "{case}");
            }
        }
    }
}

#[test]
fn commands_refuse_a_pwd_inside_a_git_directory_that_leads_outside_the_checkout() {
    let commands: [&[&str]; 4] = [
        &["verify"],
        &["gate-lock", "true"],
        &["check-agent-config", "HEAD", "HEAD"],
        &["worktree-remove", "issue-1"],
    ];
    for args in commands {
        for deleted in [false, true] {
            let fixture = Fixture::new("pwd-in-git", "");
            let elsewhere = fixture.main.with_file_name("elsewhere");
            fs::create_dir(&elsewhere).expect("create the directory");
            fs::rename(&fixture.copy, elsewhere.join(".git")).expect("move the copy");
            write(&elsewhere.join("f"), "a\n");
            fixture.assert_plant_fires(&elsewhere);
            let link = fixture.main.join(".git/x");
            if !deleted {
                std::os::unix::fs::symlink(&elsewhere, &link).expect("link the directory");
            }
            let mut command = hook(args[0]);
            command
                .args(&args[1..])
                .current_dir(&elsewhere)
                .env("PWD", &link);
            let out = run(&mut command, "");
            let case = format!("{args:?} deleted={deleted}: {}", out.text());
            assert_eq!(out.code, 1, "{case}");
            assert!(out.stderr.contains("inside a .git directory"), "{case}");
            assert!(!fixture.marker.exists(), "{case}");
            assert!(fixture.tree.is_dir(), "{case}");
        }
    }
}

#[test]
fn commands_refuse_a_directory_outside_the_checkout_left_on_a_deleted_link() {
    for args in [&["verify"][..], &["worktree-remove", "issue-1"]] {
        let fixture = Fixture::new("deleted-link", "");
        let elsewhere = fixture.main.with_file_name("elsewhere");
        fs::create_dir(&elsewhere).expect("create the directory");
        fs::rename(&fixture.copy, elsewhere.join(".git")).expect("move the copy");
        write(&elsewhere.join("f"), "a\n");
        fixture.assert_plant_fires(&elsewhere);
        // PWD still names the link the shell went through, which no longer exists.
        let mut command = hook(args[0]);
        command
            .args(&args[1..])
            .current_dir(&elsewhere)
            .env("PWD", fixture.tree.join("gone"));
        let out = run(&mut command, "");
        assert_eq!(out.code, 1, "{args:?}: {}", out.text());
        assert!(
            out.stderr.contains("through a link"),
            "{args:?}: {}",
            out.text()
        );
        assert!(!fixture.marker.exists(), "{args:?}: {}", out.text());
        assert!(fixture.tree.is_dir(), "{args:?}: {}", out.text());
    }
}

#[test]
fn a_worker_session_keeps_its_own_view_of_git() {
    let fixture = Fixture::new("worker-view", "");
    fixture.plant(Route::GitFile);
    let mut command = hook("gate-lock");
    command
        .arg("true")
        .current_dir(&fixture.tree)
        .env("AGENT_WORKER", "w-1");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
}

// The branch changes the crate, and its lint command points the worktree at the older copy before
// verify asks whether it did.
#[test]
fn verify_reads_its_own_repository_to_decide_on_the_crate_s_gates() {
    let fixture = Fixture::new("crate-diff", "");
    let (file, text) = fixture.plant_file(Route::GitFile);
    write(
        &fixture.tree.join("tools/hooks-rs/Cargo.toml"),
        "[package]\n",
    );
    write(
        &fixture.main.join(".claude/project.env"),
        "VERIFY_SANDBOX=off\nSOURCE_EXTENSIONS=\"toml\"\nLINT_CMD=\"sh plant.sh\"\n",
    );
    write(
        &fixture.tree.join("plant.sh"),
        &format!("printf '%s' '{text}' >'{}'\n", file.display()),
    );
    git(&fixture.tree, &["add", "-A"]);
    git(&fixture.tree, &["commit", "-qm", "crate"]);
    let out = fixture.hook_in(&fixture.tree, &["verify"]);
    // The gates were due: their gate-lock starts, and refuses the repointed worktree.
    assert!(
        out.stderr.contains("claude-hooks gate-lock: "),
        "{}",
        out.text()
    );
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(!fixture.stamp().exists(), "{}", out.text());
}

#[test]
fn verify_accepts_a_pwd_that_takes_it_out_of_no_worktree() {
    let fixture = Fixture::new("plain-pwd", "");
    write(&fixture.main.join(".git/info/exclude"), ".worktrees/\n");
    // The worktree's own path, then the same path left over in a shell now in the main checkout.
    for dir in [&fixture.tree, &fixture.main] {
        let mut command = hook("verify");
        command
            .current_dir(dir)
            .env("PWD", &fixture.tree)
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert_eq!(out.code, 0, "{dir:?}: {}", out.text());
    }
}

#[test]
fn verify_keeps_its_repository_when_the_git_files_change_during_the_run() {
    let fixture = Fixture::new("mid-run", "TEST_CMD=\"bash ../../../plant.sh\"\n");
    let plants: String = [Route::GitFile, Route::AdminCommondir]
        .map(|route| {
            let (file, text) = fixture.plant_file(route);
            format!("printf '%s' '{text}' >'{}'\n", file.display())
        })
        .concat();
    // The suite also fails if the pin reached it, since its own git calls need their own
    // repository.
    let script = format!(
        "env | grep -E '^GIT_(DIR|COMMON_DIR|WORK_TREE|CONFIG_(COUNT|KEY|VALUE))' && exit 1\n{plants}touch -t 200001010000 f\n"
    );
    write(&fixture.main.join("../plant.sh"), &script);
    let out = fixture.hook_in(&fixture.tree, &["verify"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!fixture.marker.exists(), "{}", out.text());
    assert!(fixture.stamp().exists(), "{}", out.text());
    fixture.assert_plant_fires(&fixture.tree);
}

#[test]
fn verify_in_the_main_checkout_keeps_its_config_when_a_commondir_appears_during_the_run() {
    let fixture = Fixture::new("mid-run-main", "TEST_CMD=\"bash ../plant.sh\"\n");
    write(&fixture.main.join(".git/info/exclude"), ".worktrees/\n");
    let (file, text) = fixture.plant_file(Route::MainCommondir);
    let script = format!(
        "printf '%s' '{text}' >'{}'\ntouch -t 200001010000 f\n",
        file.display()
    );
    write(&fixture.main.join("../plant.sh"), &script);
    let out = fixture.hook_in(&fixture.main, &["verify"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!fixture.marker.exists(), "{}", out.text());
    fixture.assert_plant_fires(&fixture.main);
}

#[test]
fn verify_leaves_a_nested_repository_s_config_unread() {
    let fixture = Fixture::new("nested-verify", "");
    let marker = planted_submodule(&fixture.tree);
    let out = fixture.hook_in(&fixture.tree, &["verify"]);
    assert!(!marker.exists(), "{}", out.text());
}

#[test]
fn verify_in_the_main_checkout_leaves_a_nested_repository_s_config_unread() {
    let fixture = Fixture::new("nested-main", "");
    let marker = planted_submodule(&fixture.main);
    let out = fixture.hook_in(&fixture.main, &["verify"]);
    assert!(!marker.exists(), "{}", out.text());
}

// A relative path in the real config resolves inside the worktree, whose files the worker writes.
#[test]
fn verify_runs_no_monitor_the_real_config_resolves_inside_the_worktree() {
    let fixture = Fixture::new("relative-monitor", "");
    git(
        &fixture.main,
        &["config", "core.fsmonitor", "./fsmonitor.sh"],
    );
    write(&fixture.main.join(".git/info/exclude"), "fsmonitor.sh\n");
    executable(
        &fixture.tree.join("fsmonitor.sh"),
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", fixture.marker.display()),
    );
    fixture.assert_plant_fires(&fixture.tree);
    let out = fixture.hook_in(&fixture.tree, &["verify"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!fixture.marker.exists(), "{}", out.text());
}

#[test]
fn worktree_remove_runs_no_monitor_the_real_config_resolves_inside_the_worktree() {
    let fixture = Fixture::new("remove-relative-monitor", "");
    git(
        &fixture.main,
        &["config", "core.fsmonitor", "./fsmonitor.sh"],
    );
    write(&fixture.main.join(".git/info/exclude"), "fsmonitor.sh\n");
    executable(
        &fixture.tree.join("fsmonitor.sh"),
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", fixture.marker.display()),
    );
    fixture.assert_plant_fires(&fixture.tree);
    let out = fixture.hook_in(&fixture.main, &["worktree-remove", "issue-1"]);
    assert!(!fixture.marker.exists(), "{}", out.text());
    assert!(!fixture.tree.exists(), "{}", out.text());
}

#[test]
fn worktree_remove_pins_the_repository_each_gh_call_reads() {
    let fixture = Fixture::new("remove-gh-pin", "");
    git(&fixture.main, &["branch", "feature/issue-2"]);
    let tip = git_stdout(&fixture.main, &["rev-parse", "HEAD"]);
    let (file, _) = fixture.plant_file(Route::MainCommondir);
    let seen = fixture.tmp.path().join("gh-git-dir");
    // The first call writes a commondir, as a live worker can before the second. It names the
    // same repository: git reads refs through such a file whatever the environment says.
    executable(
        &fixture.main.join("../bin/gh"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$GIT_DIR\" >>'{}'\necho . >'{}'\necho {tip}\n",
            seen.display(),
            file.display()
        ),
    );
    let out = fixture.hook_in(&fixture.main, &["worktree-remove", "--merged"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let pinned = format!("{}\n", fixture.main.join(".git").display());
    assert_eq!(
        fs::read_to_string(&seen).expect("gh ran"),
        pinned.repeat(2),
        "{}",
        out.text()
    );
}

#[test]
fn worktree_remove_keeps_a_worktree_whose_git_files_point_elsewhere() {
    for route in [Route::GitFile, Route::AdminCommondir] {
        for from_inside in [false, true] {
            let fixture = Fixture::new("remove-kept", "");
            fixture.plant(route);
            let from = if from_inside {
                &fixture.tree
            } else {
                &fixture.main
            };
            let out = fixture.hook_in(from, &["worktree-remove", "issue-1"]);
            assert_eq!(out.code, 0, "{route:?}: {}", out.text());
            assert!(
                out.stderr.contains("Kept .worktrees/issue-1: ")
                    && out.stderr.contains("does not point"),
                "{route:?}: {}",
                out.text()
            );
            assert!(fixture.tree.is_dir(), "{route:?}");
            assert!(!fixture.marker.exists(), "{route:?}: {}", out.text());
        }
    }
}

#[test]
fn worktree_remove_refuses_a_main_checkout_with_a_commondir() {
    for from_inside in [false, true] {
        let fixture = Fixture::new("remove-refused", "");
        fixture.plant(Route::MainCommondir);
        let from = if from_inside {
            &fixture.tree
        } else {
            &fixture.main
        };
        let out = fixture.hook_in(from, &["worktree-remove", "issue-1"]);
        assert_eq!(out.code, 1, "{}", out.text());
        assert!(
            out.stderr.starts_with("claude-hooks worktree-remove: "),
            "{}",
            out.text()
        );
        assert!(fixture.tree.is_dir());
        assert!(!fixture.marker.exists(), "{}", out.text());
    }
}

#[test]
fn worktree_remove_keeps_its_repository_when_a_commondir_changes_before_the_removal() {
    let fixture = Fixture::new("remove-mid-run", "");
    let (file, text) = fixture.plant_file(Route::AdminCommondir);
    let tip = git_stdout(&fixture.main, &["rev-parse", "HEAD"]);
    executable(
        &fixture.main.join("../bin/gh"),
        &format!(
            "#!/bin/sh\nprintf '%s' '{text}' >'{}'\ntouch -t 200001010000 '{}'\necho {tip}\n",
            file.display(),
            fixture.tree.join("f").display()
        ),
    );
    let out = fixture.hook_in(&fixture.main, &["worktree-remove", "issue-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!fixture.tree.exists(), "{}", out.text());
    assert!(!fixture.marker.exists(), "{}", out.text());
}

// Git refuses such a removal before it reads the nested repository; this fails if that changes.
#[test]
fn worktree_remove_keeps_a_worktree_holding_a_nested_repository() {
    let fixture = Fixture::new("nested-remove", "");
    let marker = planted_submodule(&fixture.tree);
    let out = fixture.hook_in(&fixture.main, &["worktree-remove", "issue-1"]);
    assert!(fixture.tree.is_dir(), "{}", out.text());
    assert!(!marker.exists(), "{}", out.text());
}
