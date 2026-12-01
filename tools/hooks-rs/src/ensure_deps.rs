use crate::common::{agent_work, anchor, git, pin_repository, Config};
use crate::pinned::Pinned;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::path::{Component, Path, PathBuf};
use std::process::{exit, Command};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mode<'a> {
    /// Clone or install; a worktree whose lockfiles are not the main checkout's is refused.
    Gate,
    /// Clone only: the Stop hook has a short timeout and nobody watching it.
    Stop,
    /// Install, on the word of whoever read the diff; a worktree needs the commit they read.
    Install(Option<&'a str>),
}

type Cloner = fn(&Path, &Path) -> io::Result<()>;

const KEYS: [&str; 3] = ["DEPS_LOCKFILES", "DEPS_DIRS", "INSTALL_CMD"];

fn list(config: &Config, key: &str) -> Vec<String> {
    config
        .get(key)
        .split_whitespace()
        .map(String::from)
        .collect()
}

/// Whether the project installs at its gates: both dependency keys are set.
pub(crate) fn lazy(config: &Config) -> bool {
    KEYS[..2].iter().all(|key| !list(config, key).is_empty())
}

/// What the dependencies of `tree` should match: the keys and each lockfile's content.
fn state(tree: &Path, config: &Config) -> String {
    let mut hash = Sha256::new();
    for key in KEYS {
        hash.update(config.get(key));
        hash.update([0]);
    }
    for lock in list(config, KEYS[0]) {
        let content = fs::read(tree.join(&lock)).ok();
        let length = content.as_ref().map(|bytes| bytes.len() as u64);
        hash.update(format!("{lock}\0{length:?}\0"));
        hash.update(content.unwrap_or_default());
    }
    format!("{:x}", hash.finalize())
}

/// Whether `path`, or the nearest part of it that exists, is reached from `root` through no link.
fn unlinked(root: &Path, path: &str) -> bool {
    let full = root.join(path);
    full.ancestors()
        .find(|at| at.symlink_metadata().is_ok())
        .is_some_and(|at| at.canonicalize().is_ok_and(|real| real == at))
}

/// Whether `tree` asks for exactly what the main checkout does: only then is its install one
/// somebody has read.
fn matches_main(tree: &Path, config: &Config, main: &Path) -> bool {
    let theirs = Config::load(main);
    let locks = list(config, KEYS[0]);
    KEYS.iter().all(|key| config.get(key) == theirs.get(key))
        && locks
            .iter()
            .all(|lock| unlinked(tree, lock) && unlinked(main, lock))
        && locks.iter().any(|lock| tree.join(lock).is_file())
        && state(tree, config) == state(main, &theirs)
}

/// Refuse a folder whose replacement could lose tracked work or write outside the tree.
fn check_folder(top: &Path, dir: &str) -> Result<(), String> {
    let inside = Path::new(dir)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if inside
        && unlinked(top, dir)
        && git(top, &["ls-files", "--", dir]).is_some_and(|tracked| tracked.is_empty())
        && git(top, &["check-ignore", "-q", "--", &format!("{dir}/")]).is_some()
    {
        return Ok(());
    }
    Err(format!(
        "DEPS_DIRS: {dir} must be a folder inside the tree, reached through no link, ignored by git and holding no tracked file"
    ))
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn clone_folder(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes());
    let (from, to) = (c(from)?, c(to)?);
    // Not `cp -c`, which copies in full where it cannot clone.
    match unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(not(target_os = "macos"))]
fn clone_folder(from: &Path, to: &Path) -> io::Result<()> {
    let done = Command::new("cp")
        .args(["-a", "--reflink=always", "--"])
        .args([from, to])
        .stderr(std::process::Stdio::null())
        .status()?;
    done.success()
        .then_some(())
        .ok_or_else(|| io::Error::other("cp cannot reflink"))
}

/// Where a clone for `to` is made ("staging"), or the folder it replaces waits ("old"): beside
/// `to`, since a sandbox can mount the git directory apart from the tree, and no rename crosses
/// mounts.
fn beside(to: &Path, role: &str) -> PathBuf {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    to.with_file_name(format!(".{name}.deps-{role}"))
}

/// Remove the folder at `path`, if any. A link there is removed, never followed.
fn clear(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Rename a new file over the stamp: a worktree reading main's never finds it missing, and a link
/// a worker planted at either path is replaced, not written through.
fn write_stamp(stamp: &Path, text: &str) -> io::Result<()> {
    let new = stamp.with_extension("new");
    let _ = fs::remove_file(&new);
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .open(&new)?;
    file.write_all(text.as_bytes())?;
    fs::rename(new, stamp)
}

/// Replace each of `top`'s folders with a clone of main's. All are cloned before any is replaced.
fn clone_all(
    main: &Path,
    top: &Path,
    stamp: &Path,
    dirs: &[String],
    cloner: Cloner,
) -> io::Result<()> {
    let done = clone_then_swap(main, top, stamp, dirs, cloner);
    for dir in dirs {
        for role in ["staging", "old"] {
            let _ = clear(&beside(&top.join(dir), role));
        }
    }
    done
}

fn clone_then_swap(
    main: &Path,
    top: &Path,
    stamp: &Path,
    dirs: &[String],
    cloner: Cloner,
) -> io::Result<()> {
    for dir in dirs {
        let (from, to) = (main.join(dir), top.join(dir));
        // A virtualenv names its own path inside its files.
        if !from.symlink_metadata()?.is_dir() || from.join("pyvenv.cfg").exists() {
            return Err(io::Error::other("not a folder to clone"));
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        for role in ["staging", "old"] {
            clear(&beside(&to, role))?;
        }
        cloner(&from, &beside(&to, "staging"))?;
    }
    // A swap cut short must not pass for the folders the old stamp was made for.
    write_stamp(stamp, "installing\n")?;
    for dir in dirs {
        let to = top.join(dir);
        let old = beside(&to, "old");
        // Renamed aside, not deleted first: a run killed here loses no half of a folder.
        match fs::rename(&to, &old) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        if let Err(error) = fs::rename(beside(&to, "staging"), &to) {
            let _ = fs::rename(&old, &to);
            return Err(error);
        }
    }
    Ok(())
}

/// Lock a tree's git directory, `kind` being `LOCK_EX` for the run that changes the tree's folders
/// and `LOCK_SH` for one that clones them. Held until the returned file drops. The lock is on the
/// directory itself, so there is no lock file to plant.
#[allow(unsafe_code)]
fn lock(git_dir: &Path, kind: libc::c_int, wait: bool) -> Result<fs::File, String> {
    let how = kind | if wait { 0 } else { libc::LOCK_NB };
    let held = fs::File::open(git_dir).and_then(|dir| {
        let take = |how| match unsafe { libc::flock(dir.as_raw_fd(), how) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        };
        take(how | libc::LOCK_NB).or_else(|error| {
            if !wait || error.kind() != io::ErrorKind::WouldBlock {
                return Err(error);
            }
            // Anything that opens the folder can hold its lock, so a wait is never silent.
            eprintln!(
                "waiting for the lock on {}, which another process holds",
                git_dir.display()
            );
            take(how)
        })?;
        Ok(dir)
    });
    held.map_err(|error| {
        format!(
            "cannot lock {}, which another ensure-deps may hold: {error}",
            git_dir.display()
        )
    })
}

/// Why no install runs in `top` yet, and the command that runs it once its diff is read.
fn unread(top: &Path, config: &Config, why: &str) -> String {
    let locks = list(config, KEYS[0]);
    let mut status = vec!["status", "--porcelain", "--untracked-files=all", "--"];
    status.push(".claude/project.env");
    status.extend(locks.iter().map(String::as_str));
    // The command below would fail: it installs only what a commit holds.
    if let Some(changed) = git(top, &status).filter(|changed| !changed.is_empty()) {
        return format!(
            "{why}. These are not committed in {}:\n{changed}\ncommit them first, on their own, and the next gate prints the command that installs them",
            top.display()
        );
    }
    let exe = std::env::current_exe().unwrap_or_default();
    format!(
        "{why}. Close the worker session in {}, read the diff of the lockfiles ({}), .claude/project.env and the package manifests, then run in that directory, with nothing uncommitted or untracked there (`git stash push -u -m <tag>` first, `git stash apply <sha>` after, the <sha> from `git stash list --format='%H %gs'`):\n  {} ensure-deps --install {}\nwhich runs: {}",
        top.display(),
        config.get(KEYS[0]),
        exe.display(),
        git(top, &["rev-parse", "HEAD"]).unwrap_or_default(),
        config.get(KEYS[2])
    )
}

/// Refuse unless HEAD is `head` and the tree is on disk as that commit holds it, read from the
/// lead's store: a worker writes the shared objects, which git does not rehash on a read.
fn as_committed(main: &Path, top: &Path, config: &Config, head: &str) -> Result<(), String> {
    if git(top, &["rev-parse", "HEAD"]).as_deref() != Some(head) {
        return Err(format!("HEAD is not {head}"));
    }
    let store = agent_work(main)
        .and_then(|work| Pinned::new(&main.join(".git"), &work))
        .filter(|store| store.fetch_local(head))
        .ok_or_else(|| format!("could not copy commit {head} into the lead's store"))?;
    let mut paths = list(config, KEYS[0]);
    paths.push(".claude/project.env".into());
    for path in paths {
        let spec = format!("{head}:{path}");
        let committed = store.read(&["rev-parse", "--verify", &spec]);
        let on_disk = git(top, &["hash-object", "--no-filters", "--", &path]);
        if !unlinked(top, &path) || on_disk != committed {
            return Err(format!("{path} differs from commit {head}"));
        }
    }
    // The install reads more than those: an `.npmrc` alone can have it run code.
    match store.changes(top, head, &list(config, KEYS[1])) {
        Some(files) if files.is_empty() => Ok(()),
        Some(files) => Err(format!("the tree differs from commit {head} in:\n{files}")),
        None => Err(format!("git could not compare the tree with commit {head}")),
    }
}

fn install(top: &Path, command: &str) -> Result<(), String> {
    let mut run = Command::new("bash");
    run.args(["-c", command]).current_dir(top);
    // A git hook exports these, and a package manager's own git calls must not land here.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_PREFIX",
    ] {
        run.env_remove(name);
    }
    if run.status().is_ok_and(|status| status.success()) {
        return Ok(());
    }
    Err(format!("INSTALL_CMD failed: {command}"))
}

fn sync(top: &Path, config: &Config, mode: Mode, cloner: Cloner) -> Result<(), String> {
    if !lazy(config) {
        return Ok(());
    }
    let dirs = list(config, KEYS[1]);
    for (i, dir) in dirs.iter().enumerate() {
        // One folder's swap would delete the other's.
        let (this, before) = (Path::new(dir), &dirs[..i]);
        if before
            .iter()
            .any(|other| this.starts_with(other) || Path::new(other).starts_with(this))
        {
            return Err(format!(
                "DEPS_DIRS: {dir} repeats, holds or lies in another of its folders"
            ));
        }
        check_folder(top, dir)?;
    }
    let git_dir: PathBuf = git(top, &["rev-parse", "--absolute-git-dir"])
        .ok_or("git cannot name this tree's git directory")?
        .into();
    let wait = mode != Mode::Stop;
    let _turn = lock(&git_dir, libc::LOCK_EX, wait)?;
    // The state the folders were made for, then the folders that existed.
    let stamp = git_dir.join("deps-stamp");
    let made_for = |stamp: &Path| fs::read_to_string(stamp).ok();
    if !matches!(mode, Mode::Install(_)) {
        let wanted = state(top, config);
        let current = made_for(&stamp).is_some_and(|text| {
            let mut lines = text.lines();
            lines.next() == Some(&wanted) && lines.all(|dir| top.join(dir).is_dir())
        });
        if current {
            return Ok(());
        }
    }
    let record = || {
        let mut text = state(top, config) + "\n";
        for dir in dirs.iter().filter(|dir| top.join(dir).is_dir()) {
            text += &format!("{dir}\n");
        }
        write_stamp(&stamp, &text).map_err(|error| format!("{}: {error}", stamp.display()))
    };

    let command = config.get(KEYS[2]);
    let mut differs = false;
    if let Some((main, Some(_))) = anchor(top)? {
        if let Mode::Install(head) = mode {
            let read = match head {
                Some(head) => as_committed(&main, top, config, head),
                None => Err("in a .worktrees tree, --install must name the commit".to_owned()),
            };
            read.map_err(|why| unread(top, config, &why))?;
        } else if matches_main(top, config, &main) {
            // Main's own run, which changes the folders, holds its tree exclusively.
            let _source = lock(&main.join(".git"), libc::LOCK_SH, wait)?;
            // No stamp means main was installed by hand, which is trusted.
            let behind = made_for(&main.join(".git/deps-stamp"))
                .is_some_and(|text| text.lines().next() != Some(&state(top, config)));
            if !behind && clone_all(&main, top, &stamp, &dirs, cloner).is_ok() {
                return record();
            }
        } else {
            differs = true;
        }
    }
    if command.is_empty() {
        return Ok(());
    }
    if differs {
        return Err(unread(
            top,
            config,
            "the lockfiles or dependency keys differ from the main checkout's, so no gate installs here",
        ));
    }
    if mode == Mode::Stop {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        return Err(format!(
            "the dependencies of {} are not installed for its lockfiles. Run in that directory:\n  {} ensure-deps",
            top.display(),
            exe.display()
        ));
    }
    // Left in place by a failed install, so a half-made folder is never cloned or trusted.
    write_stamp(&stamp, "installing\n").map_err(|error| format!("{}: {error}", stamp.display()))?;
    install(top, &command)?;
    record()
}

/// Make the dependency folders of the current directory's tree match its lockfiles.
pub(crate) fn ensure(config: &Config, mode: Mode) -> Result<(), String> {
    if !lazy(config) {
        return Ok(());
    }
    let top = git(".", &["rev-parse", "--show-toplevel"]).ok_or("not in a git work tree")?;
    sync(Path::new(&top), config, mode, clone_folder)
}

pub fn run(args: &[String]) {
    pin_repository("ensure-deps");
    let mode = match args {
        [] => Mode::Gate,
        [flag] if flag == "--install" => Mode::Install(None),
        [flag, head] if flag == "--install" => Mode::Install(Some(head)),
        _ => {
            eprintln!("Usage: .claude/bin/claude-hooks ensure-deps [--install [<commit id>]]");
            exit(1)
        }
    };
    let top = crate::added_lines::git_loud(&["rev-parse", "--show-toplevel"])
        .unwrap_or_else(|code| exit(code));
    if std::env::set_current_dir(top).is_err() {
        exit(1)
    }
    if let Err(reason) = ensure(&Config::load("."), mode) {
        eprintln!("ensure-deps: {reason}");
        exit(1)
    }
}

#[cfg(test)]
mod tests {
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
    }

    impl Drop for Trees {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Trees {
        fn new(test: &str, dirs: &[&str]) -> Trees {
            let root =
                std::env::temp_dir().join(format!("claude-hooks-{}-{test}", std::process::id()));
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
            Trees { root, main, wt }
        }

        fn sync(&self, cloner: Cloner) {
            let config = Config::load(&self.wt);
            assert_eq!(sync(&self.wt, &config, Mode::Gate, cloner), Ok(()));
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
        std::fs::write(trees.main.join(".git/deps-stamp"), "other\n").expect("stamp");
        trees.sync(copy);
        assert_eq!(trees.read("node_modules/log"), "installed\n");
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
}
