use super::*;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status();
    assert!(done.is_ok_and(|status| status.success()), "git {args:?}");
}

/// A main checkout with installed folders and a worktree of it, removed on drop.
struct Trees {
    root: PathBuf,
    main: PathBuf,
    wt: PathBuf,
    /// The lead's state directory, where main's stamp lives.
    state: PathBuf,
}

impl Drop for Trees {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Trees {
    fn new(test: &str, dirs: &[&str]) -> Trees {
        let root = std::env::temp_dir().join(format!("claude-hooks-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let main = root.join("main");
        std::fs::create_dir_all(main.join(".claude")).expect("the fixture");
        git(&main, &["init", "-q", "-b", "main"]);
        let ignored = dirs.join("/\n") + "/\n.worktrees/\n";
        std::fs::write(main.join(".gitignore"), ignored).expect("ignore");
        std::fs::write(main.join("lock"), "v1\n").expect("lock");
        let profile = format!(
                "DEPS_LOCKFILES=lock\nDEPS_DIRS='{}'\nINSTALL_CMD='mkdir -p node_modules && echo installed >>node_modules/log'\n",
                dirs.join(" ")
            );
        std::fs::write(main.join(".claude/project.env"), profile).expect("profile");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "init"]);
        for dir in dirs {
            std::fs::create_dir(main.join(dir)).expect("main's folder");
            std::fs::write(main.join(dir).join("pkg"), "main\n").expect("main's package");
        }
        git(
            &main,
            &["worktree", "add", "-q", "-b", "feature/x", ".worktrees/x"],
        );
        let wt = main
            .join(".worktrees/x")
            .canonicalize()
            .expect("the worktree");
        let state = root.join("work");
        Trees {
            root,
            main,
            wt,
            state,
        }
    }

    fn sync(&self, cloner: Cloner) {
        let config = Config::load(&self.wt);
        assert_eq!(
            sync(&self.wt, &config, Mode::Gate, cloner, &self.state),
            Ok(())
        );
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.wt.join(file)).unwrap_or_default()
    }
}

// Stands in for a copy-on-write clone, which ubuntu's filesystem refuses.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let done = Command::new("cp").arg("-a").args([from, to]).status()?;
    done.success()
        .then_some(())
        .ok_or_else(|| io::Error::other("cp failed"))
}

// The real clone succeeds on APFS, so only an injected failure reaches this path on a Mac.
#[test]
fn a_filesystem_without_copy_on_write_installs() {
    let trees = Trees::new("no-cow", &["node_modules"]);
    trees.sync(|_, _| Err(io::Error::from_raw_os_error(libc::ENOTSUP)));
    assert_eq!(trees.read("node_modules/log"), "installed\n");
}

#[test]
fn a_match_clones_mains_folder_and_runs_no_install() {
    let trees = Trees::new("cloned", &["node_modules"]);
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/pkg"), "main\n");
    trees.sync(|_, _| Err(io::Error::other("a second clone")));
    assert_eq!(trees.read("node_modules/log"), "");
}

#[test]
fn a_virtualenv_in_main_is_installed() {
    let trees = Trees::new("venv", &["node_modules"]);
    std::fs::write(trees.main.join("node_modules/pyvenv.cfg"), "home\n").expect("venv");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
}

#[test]
fn a_main_stamp_for_other_lockfiles_installs() {
    let trees = Trees::new("behind", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    std::fs::write(trees.state.join("deps-stamp"), "other\n").expect("stamp");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
}

#[test]
fn a_stamp_left_in_mains_git_directory_is_not_trusted() {
    let trees = Trees::new("old-place", &["node_modules"]);
    std::fs::write(trees.main.join(".git/deps-stamp"), "other\n").expect("stamp");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/pkg"), "main\n");
    assert_eq!(trees.read("node_modules/log"), "");
}

fn fifo(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).expect("a path");
    #[allow(unsafe_code)]
    let made = unsafe { libc::mkfifo(name.as_ptr(), 0o600) };
    assert_eq!(made, 0, "mkfifo");
}

#[test]
fn a_fifo_at_mains_stamp_is_skipped_and_installs() {
    let trees = Trees::new("fifo-main", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    fifo(&trees.state.join("deps-stamp"));
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
}

#[test]
fn a_fifo_at_the_trees_own_stamp_is_skipped_without_blocking() {
    let trees = Trees::new("fifo-own", &["node_modules"]);
    fifo(&trees.main.join(".git/worktrees/x/deps-stamp"));
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/pkg"), "main\n");
}

#[test]
fn a_link_or_a_group_writable_file_at_mains_stamp_installs() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let trees = Trees::new("odd-main", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    let stamp = trees.state.join("deps-stamp");
    let good = format!("{}\n", state(&trees.main, &Config::load(&trees.main)));
    std::fs::write(trees.root.join("real"), &good).expect("real");
    symlink(trees.root.join("real"), &stamp).expect("link");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
    std::fs::remove_file(&stamp).expect("unlink");
    std::fs::remove_dir_all(trees.wt.join("node_modules")).expect("reset");
    std::fs::remove_file(trees.main.join(".git/worktrees/x/deps-stamp")).expect("reset");
    std::fs::write(&stamp, &good).expect("stamp");
    std::fs::set_permissions(&stamp, std::fs::Permissions::from_mode(0o666)).expect("mode");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
}

#[test]
fn a_regular_private_stamp_for_these_lockfiles_clones() {
    let trees = Trees::new("good-main", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    let good = format!("{}\n", state(&trees.main, &Config::load(&trees.main)));
    write_stamp(&trees.state.join("deps-stamp"), &good).expect("stamp");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/pkg"), "main\n");
    assert_eq!(trees.read("node_modules/log"), "");
}

#[test]
fn a_failing_second_folder_leaves_the_first_alone() {
    let trees = Trees::new("second", &["node_modules", "other"]);
    std::fs::create_dir(trees.wt.join("node_modules")).expect("the old folder");
    std::fs::write(trees.wt.join("node_modules/pkg"), "old\n").expect("the old package");
    trees.sync(|from, to| {
        if from.ends_with("other") {
            return Err(io::Error::other("refused"));
        }
        copy(from, to)
    });
    assert_eq!(trees.read("node_modules/pkg"), "old\n");
    assert_eq!(trees.read("node_modules/log"), "installed\n");
    assert!(!trees.wt.join(".node_modules.deps-staging").exists());
}

#[test]
#[allow(unsafe_code)]
fn a_run_holds_the_tree_while_it_works() {
    let trees = Trees::new("held", &["node_modules"]);
    trees.sync(|from, to| {
        let dir = std::fs::File::open(to.with_file_name("../../.git/worktrees/x"))?;
        if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Err(io::Error::other("nobody holds the tree"));
        }
        copy(from, to)
    });
    assert_eq!(trees.read("node_modules/pkg"), "main\n");
}

#[test]
#[allow(unsafe_code)]
fn a_clone_holds_the_main_checkouts_tree() {
    let trees = Trees::new("source", &["node_modules"]);
    trees.sync(|from, to| {
        let dir = std::fs::File::open(from.with_file_name(".git"))?;
        if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Err(io::Error::other("nobody holds main"));
        }
        copy(from, to)
    });
    assert_eq!(trees.read("node_modules/pkg"), "main\n");
}

#[test]
fn a_failed_swap_keeps_the_old_folder_and_trusts_no_stamp() {
    let dirs = ["node_modules", "other"];
    let trees = Trees::new("swap", &dirs);
    for dir in dirs {
        std::fs::create_dir(trees.wt.join(dir)).expect("the old folder");
        std::fs::write(trees.wt.join(dir).join("pkg"), "old\n").expect("the old package");
    }
    let stamp = trees.main.join(".git/worktrees/x/deps-stamp");
    std::fs::write(&stamp, "current\n").expect("stamp");
    // A cloner that leaves nothing for the second folder fails its swap.
    let done = clone_all(
        &trees.main,
        &trees.wt,
        &stamp,
        &dirs.map(String::from),
        |from, to| {
            if from.ends_with("other") {
                return Ok(());
            }
            copy(from, to)
        },
    );
    assert!(done.is_err());
    let left = std::fs::read_to_string(&stamp).unwrap_or_default();
    assert_eq!(left, "installing\n");
    assert_eq!(trees.read("node_modules/pkg"), "main\n");
    assert_eq!(trees.read("other/pkg"), "old\n");
    assert!(!trees.wt.join(".node_modules.deps-old").exists());
}

#[test]
fn a_clone_is_staged_beside_its_destination() {
    let trees = Trees::new("staged", &["node_modules"]);
    trees.sync(|from, to| {
        copy(from, to)?;
        std::fs::write(to.join("staged-at"), to.display().to_string())
    });
    let beside = trees.wt.join(".node_modules.deps-staging");
    assert_eq!(
        trees.read("node_modules/staged-at"),
        beside.display().to_string()
    );
}
