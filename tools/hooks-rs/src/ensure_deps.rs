use crate::common::{anchor, git, pin_repository, Config};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::{exit, Command};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    /// Clone or install; a worktree whose lockfiles are not the main checkout's is refused.
    Gate,
    /// Clone only: the Stop hook has a short timeout and nobody watching it.
    Stop,
    /// Install, on the word of whoever read the lockfiles.
    Install,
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

/// Replace each of `top`'s folders with a clone of main's. All are cloned before any is replaced.
fn clone_all(
    main: &Path,
    top: &Path,
    staging: &Path,
    dirs: &[String],
    cloner: Cloner,
) -> io::Result<()> {
    let _ = fs::remove_dir_all(staging);
    fs::create_dir_all(staging)?;
    let done = clone_then_swap(main, top, staging, dirs, cloner);
    let _ = fs::remove_dir_all(staging);
    done
}

fn clone_then_swap(
    main: &Path,
    top: &Path,
    staging: &Path,
    dirs: &[String],
    cloner: Cloner,
) -> io::Result<()> {
    for (i, dir) in dirs.iter().enumerate() {
        let from = main.join(dir);
        // A virtualenv names its own path inside its files.
        if !from.symlink_metadata()?.is_dir() || from.join("pyvenv.cfg").exists() {
            return Err(io::Error::other("not a folder to clone"));
        }
        cloner(&from, &staging.join(i.to_string()))?;
    }
    for (i, dir) in dirs.iter().enumerate() {
        let to = top.join(dir);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if to.exists() {
            fs::rename(&to, staging.join(format!("old-{i}")))?;
        }
        fs::rename(staging.join(i.to_string()), &to)?;
    }
    Ok(())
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
    for dir in &dirs {
        check_folder(top, dir)?;
    }
    let git_dir: PathBuf = git(top, &["rev-parse", "--absolute-git-dir"])
        .ok_or("git cannot name this tree's git directory")?
        .into();
    // The state the folders were made for, then the folders that existed.
    let stamp = git_dir.join("deps-stamp");
    let made_for = |stamp: &Path| fs::read_to_string(stamp).ok();
    if mode != Mode::Install {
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
        fs::write(&stamp, text).map_err(|error| format!("{}: {error}", stamp.display()))
    };

    let command = config.get(KEYS[2]);
    let mut unread = false;
    if let Some((main, Some(_))) = anchor(top)?.filter(|_| mode != Mode::Install) {
        if matches_main(top, config, &main) {
            // No stamp means main was installed by hand, which is trusted.
            let behind = made_for(&main.join(".git/deps-stamp"))
                .is_some_and(|text| text.lines().next() != Some(&state(top, config)));
            if !behind
                && clone_all(&main, top, &git_dir.join("deps-staging"), &dirs, cloner).is_ok()
            {
                return record();
            }
        } else {
            unread = true;
        }
    }
    if command.is_empty() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let (exe, at) = (exe.display(), top.display());
    if unread {
        return Err(format!(
            "the lockfiles ({}) or dependency keys of {at} differ from the main checkout's, so no gate installs here. Read the diff, then run in that directory:\n  {exe} ensure-deps --install\nwhich runs: {command}",
            config.get(KEYS[0])
        ));
    }
    if mode == Mode::Stop {
        return Err(format!(
            "the dependencies of {at} are not installed for its lockfiles. Run in that directory:\n  {exe} ensure-deps"
        ));
    }
    // Left in place by a failed install, so a half-made folder is never cloned or trusted.
    fs::write(&stamp, "installing\n").map_err(|error| format!("{}: {error}", stamp.display()))?;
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
        [flag] if flag == "--install" => Mode::Install,
        _ => {
            eprintln!("Usage: .claude/bin/claude-hooks ensure-deps [--install]");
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
