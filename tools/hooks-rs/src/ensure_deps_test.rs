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
fn an_unreadable_main_profile_is_an_error_and_clones_nothing() {
    let trees = Trees::new("unread-main", &["node_modules"]);
    let config = Config::load(&trees.wt);
    std::fs::write(trees.main.join(".claude/project.env"), b"X=\xff\n").expect("spoil");
    let done = sync(&trees.wt, &config, Mode::Gate, copy, &trees.state);
    assert!(
        matches!(&done, Err(reason) if reason.contains("cannot read")),
        "{done:?}"
    );
    assert!(!trees.wt.join("node_modules").exists());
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
    // Through write_stamp, so a umask of 002 does not make it refused instead of behind.
    write_stamp(&trees.state.join("deps-stamp"), "other\n").expect("stamp");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
}

#[test]
fn a_stamp_left_in_mains_git_directory_is_never_read_but_stops_a_clone() {
    let trees = Trees::new("old-place", &["node_modules"]);
    // An old stamp for these very lockfiles must not pass for a current one.
    let good = format!("{}\n", state(&trees.main, &Config::load(&trees.main)));
    std::fs::write(trees.main.join(".git/deps-stamp"), good).expect("stamp");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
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

fn mains_good_stamp(trees: &Trees) -> String {
    std::fs::create_dir_all(&trees.state).expect("state");
    let wanted = state(&trees.main, &Config::load(&trees.main));
    format!("{}\n", keyed(&wanted, &trees.main))
}

#[test]
fn a_link_at_mains_stamp_installs() {
    let trees = Trees::new("link-main", &["node_modules"]);
    let good = mains_good_stamp(&trees);
    std::fs::write(trees.root.join("real"), &good).expect("real");
    std::os::unix::fs::symlink(trees.root.join("real"), trees.state.join("deps-stamp"))
        .expect("link");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
}

#[test]
fn a_group_writable_mains_stamp_installs() {
    use std::os::unix::fs::PermissionsExt;
    let trees = Trees::new("mode-main", &["node_modules"]);
    let stamp = trees.state.join("deps-stamp");
    let good = mains_good_stamp(&trees);
    std::fs::write(&stamp, good).expect("stamp");
    std::fs::set_permissions(&stamp, std::fs::Permissions::from_mode(0o666)).expect("mode");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
}

#[test]
fn a_write_of_mains_stamp_keeps_its_inode_and_makes_it_private() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let trees = Trees::new("inode", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    let stamp = trees.state.join("deps-stamp");
    // Longer than what replaces it, so a write that does not cut the file leaves a tail.
    for (before, mode) in [("", 0o444), ("a much longer old line\n", 0o666)] {
        let _ = std::fs::remove_file(&stamp);
        std::fs::write(&stamp, before).expect("stamp");
        std::fs::set_permissions(&stamp, std::fs::Permissions::from_mode(mode)).expect("mode");
        let inode = std::fs::metadata(&stamp).expect("stat").ino();
        write_main_stamp(&stamp, "new\n").expect("stamp");
        let meta = std::fs::metadata(&stamp).expect("stat");
        assert_eq!(meta.ino(), inode);
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(&stamp).expect("read"), "new\n");
    }
}

#[test]
fn what_is_no_stamp_at_mains_path_is_replaced_and_never_written_through() {
    let trees = Trees::new("replaced", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    let (stamp, other) = (trees.state.join("deps-stamp"), trees.root.join("other"));
    std::fs::write(&other, "keep\n").expect("other");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o644)).expect("mode");
    let plant: [&dyn Fn(); 4] = [
        &|| {},
        &|| std::os::unix::fs::symlink(&other, &stamp).expect("link"),
        &|| std::fs::hard_link(&other, &stamp).expect("hard link"),
        &|| fifo(&stamp),
    ];
    for plant in plant {
        let _ = std::fs::remove_file(&stamp);
        plant();
        write_main_stamp(&stamp, "new\n").expect("stamp");
        assert!(std::fs::symlink_metadata(&stamp).expect("stat").is_file());
        assert_eq!(std::fs::read_to_string(&stamp).expect("read"), "new\n");
        assert_eq!(std::fs::read_to_string(&other).expect("other"), "keep\n");
        let mode = std::fs::metadata(&other)
            .expect("other")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o644);
    }
    std::fs::remove_file(&stamp).expect("remove");
    std::fs::create_dir(&stamp).expect("folder");
    assert!(write_main_stamp(&stamp, "new\n").is_err() && stamp.is_dir());
}

#[test]
fn mains_stamp_of_another_user_is_replaced_not_written_into() {
    use std::os::unix::fs::MetadataExt;
    let trees = Trees::new("uid-write", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    let stamp = trees.state.join("deps-stamp");
    std::fs::write(&stamp, "old\n").expect("stamp");
    let found = std::fs::metadata(&stamp).expect("stat");
    write_main_stamp_as(&stamp, "new\n", found.uid().wrapping_add(1)).expect("stamp");
    assert_ne!(std::fs::metadata(&stamp).expect("stat").ino(), found.ino());
}

#[test]
fn a_stamp_of_another_user_is_refused() {
    let trees = Trees::new("uid", &["node_modules"]);
    let good = mains_good_stamp(&trees);
    let stamp = trees.state.join("deps-stamp");
    write_stamp(&stamp, &good).expect("stamp");
    use std::os::unix::fs::MetadataExt;
    let own = std::fs::metadata(&stamp).expect("stat").uid();
    assert!(matches!(read_stamp_as(&stamp, true, own), Stamp::Text(_)));
    assert!(read_stamp_as(&stamp, true, own.wrapping_add(1)) == Stamp::Refused);
    assert!(matches!(
        read_stamp_as(&stamp, false, own.wrapping_add(1)),
        Stamp::Text(_)
    ));
}

#[test]
fn a_stamp_made_for_another_checkout_with_the_same_name_installs() {
    let trees = Trees::new("other-clone", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    let wanted = state(&trees.main, &Config::load(&trees.main));
    let theirs = format!("{}\n", keyed(&wanted, &trees.root.join("elsewhere/main")));
    write_stamp(&trees.state.join("deps-stamp"), &theirs).expect("stamp");
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/log"), "installed\n");
}

#[test]
fn without_a_state_directory_main_is_not_trusted_and_gates_in_main_fail() {
    let trees = Trees::new("no-state", &["node_modules"]);
    let config = Config::load(&trees.wt);
    assert_eq!(
        sync(&trees.wt, &config, Mode::Gate, copy, Path::new("")),
        Ok(())
    );
    assert_eq!(trees.read("node_modules/log"), "installed\n");
    let main = Config::load(&trees.main);
    assert!(sync(&trees.main, &main, Mode::Gate, copy, Path::new("")).is_err());
}

#[test]
fn a_regular_private_stamp_for_these_lockfiles_clones() {
    let trees = Trees::new("good-main", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    let good = mains_good_stamp(&trees);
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
        &|| write_stamp(&stamp, "installing\n").map_err(|error| error.to_string()),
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
fn a_stamp_that_cannot_be_marked_installing_runs_no_install() {
    let trees = Trees::new("unmarked", &["node_modules"]);
    let stamp = trees.main.join(".git/worktrees/x/deps-stamp");
    std::fs::create_dir(stamp).expect("a folder where the stamp goes");
    let config = Config::load(&trees.wt);
    let refused = |_: &Path, _: &Path| Err(io::Error::other("no clone"));
    let done = sync(&trees.wt, &config, Mode::Gate, refused, &trees.state);
    assert!(done.is_err(), "{done:?}");
    // The stamp's last write fails too, so only the folder shows whether the install ran.
    assert_eq!(trees.read("node_modules/log"), "");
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

fn stamp_in(trees: &Trees, text: &str) -> PathBuf {
    std::fs::create_dir_all(&trees.state).expect("state");
    let path = trees.state.join("deps-stamp");
    // Written 0600 whatever the umask: a stamp another user can write is refused.
    write_stamp(&path, text).expect("stamp");
    path
}

fn own_uid(path: &Path) -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).expect("stat").uid()
}

#[test]
fn a_device_reads_as_a_missing_stamp_and_a_fifo_stays_refused() {
    assert!(read_stamp(Path::new("/dev/null"), true) == Stamp::Absent);
    let trees = Trees::new("device", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    let pipe = trees.state.join("pipe");
    fifo(&pipe);
    assert!(read_stamp(&pipe, true) == Stamp::Refused);
}

#[test]
fn a_main_with_no_stamp_clones() {
    // What a worker's sandbox shows for main's missing stamp is a device, which reads as this.
    let trees = Trees::new("absent-clones", &["node_modules"]);
    trees.sync(copy);
    assert_eq!(trees.read("node_modules/pkg"), "main\n");
    assert_eq!(trees.read("node_modules/log"), "");
}

#[test]
fn mains_placeholder_stamp_reads_as_no_stamp_only_when_it_is_the_whole_file() {
    // (stamp, old stamp in main's git directory, cloned)
    for (stamp, old, cloned) in [
        (NO_STAMP, false, true),
        (NO_STAMP, true, false),
        ("none\nmore\n", false, false),
        ("", false, false),
    ] {
        let trees = Trees::new("placeholder", &["node_modules"]);
        std::fs::create_dir_all(&trees.state).expect("state");
        write_stamp(&trees.state.join("deps-stamp"), stamp).expect("stamp");
        if old {
            std::fs::write(trees.main.join(".git/deps-stamp"), "old\n").expect("old");
        }
        trees.sync(copy);
        let log = if cloned { "" } else { "installed\n" };
        assert_eq!(trees.read("node_modules/log"), log, "{stamp:?} {old}");
    }
}

#[test]
fn a_stamp_of_the_cap_reads_and_one_byte_more_is_refused() {
    let trees = Trees::new("cap", &["node_modules"]);
    let path = stamp_in(&trees, &"a".repeat(STAMP_CAP as usize));
    let uid = own_uid(&path);
    let read = read_stamp_as(&path, true, uid);
    assert!(matches!(read, Stamp::Text(text) if text.len() as u64 == STAMP_CAP));
    std::fs::write(&path, "a".repeat(STAMP_CAP as usize + 1)).expect("stamp");
    assert!(read_stamp_as(&path, true, uid) == Stamp::Refused);
}

#[allow(unsafe_code)]
fn set_umask(mask: libc::mode_t) -> libc::mode_t {
    unsafe { libc::umask(mask) }
}

#[test]
fn a_stamp_is_written_private_whatever_the_umask() {
    use std::os::unix::fs::PermissionsExt;
    let trees = Trees::new("mode-write", &["node_modules"]);
    std::fs::create_dir_all(&trees.state).expect("state");
    let path = trees.state.join("deps-stamp");
    // A umask of 0 leaves 0666 on a file created without an explicit mode.
    let before = set_umask(0);
    let done = write_stamp(&path, "x\n");
    set_umask(before);
    done.expect("stamp");
    let mode = std::fs::metadata(&path).expect("stat").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_group_or_other_write_bit_refuses_a_private_stamp_each_alone() {
    use std::os::unix::fs::PermissionsExt;
    let trees = Trees::new("bits", &["node_modules"]);
    let path = stamp_in(&trees, "x\n");
    let uid = own_uid(&path);
    for (mode, refused) in [
        (0o600, false),
        (0o644, false),
        (0o620, true),
        (0o602, true),
        (0o666, true),
    ] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("mode");
        let read = read_stamp_as(&path, true, uid);
        assert_eq!(read == Stamp::Refused, refused, "mode {mode:o}");
    }
}
