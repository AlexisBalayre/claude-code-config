use crate::common::{agent_work, anchor, git, pin_repository, Config};
use crate::pinned::{is_manifest, Pinned};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::path::{Component, Path, PathBuf};
use std::process::exit;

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
fn matches_main(tree: &Path, config: &Config, main: &Path) -> Result<bool, String> {
    let theirs = Config::read(main)?;
    let locks = list(config, KEYS[0]);
    Ok(KEYS.iter().all(|key| config.get(key) == theirs.get(key))
        && locks
            .iter()
            .all(|lock| unlinked(tree, lock) && unlinked(main, lock))
        && locks.iter().any(|lock| tree.join(lock).is_file())
        && state(tree, config) == state(main, &theirs))
}

/// Whether `file`, a path from the tree's root, declares dependencies.
pub(crate) fn declares(config: &Config, file: &str) -> bool {
    file == ".claude/project.env"
        || is_manifest(file)
        // git names a staged file without the `./` a key may write.
        || list(config, KEYS[0])
            .iter()
            .any(|lock| lock.strip_prefix("./").unwrap_or(lock) == file)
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
    let done = std::process::Command::new("cp")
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

/// Rename a new file over the stamp: the path is never missing, and a link a worker planted at
/// either path is replaced, not written through.
fn write_stamp(stamp: &Path, text: &str) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let new = stamp.with_extension("new");
    let _ = fs::remove_file(&new);
    // Private, so the read below, which refuses a file others can write, accepts it.
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(text.as_bytes())?;
    fs::rename(new, stamp)
}

/// Write main's stamp into the file already there. A run of this checkout reads it only under the
/// lock its writer holds alone, and a first line cut short matches nothing. Anything else at the
/// path (nothing, a link, a FIFO, a file that has another hard link or another owner than `uid`, or
/// cannot be opened) is replaced by `write_stamp`, so the path is never left without what was there
/// or the new stamp. A folder there fails the write.
fn write_main_stamp_as(stamp: &Path, text: &str, uid: u32) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let open = |options: &mut fs::OpenOptions| {
        options
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(stamp)
    };
    let check = |file: &fs::File| {
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.uid() != uid {
            return Err(io::Error::other("not a stamp to write into"));
        }
        Ok(())
    };
    let own = open(fs::File::options().read(true)).and_then(|found| {
        check(&found)?;
        // What the reader accepts, and what lets an empty file of another mode be written.
        found.set_permissions(fs::Permissions::from_mode(0o600))?;
        let file = open(fs::File::options().write(true))?;
        // The path may name another file by now.
        check(&file)?;
        Ok(file)
    });
    let Ok(mut file) = own else {
        return write_stamp(stamp, text);
    };
    file.set_len(0)?;
    file.write_all(text.as_bytes())
}

#[allow(unsafe_code)]
fn write_main_stamp(stamp: &Path, text: &str) -> io::Result<()> {
    write_main_stamp_as(stamp, text, unsafe { libc::geteuid() })
}

/// The first line of main's stamp: the state and the main checkout, so that two clones sharing a
/// state directory (it is named for the checkout's folder) never read each other's.
fn keyed(wanted: &str, main: &Path) -> String {
    let main = main.canonicalize().unwrap_or_else(|_| main.into());
    format!("{wanted} {}", main.display())
}

/// What a stamp path holds.
#[derive(PartialEq)]
enum Stamp {
    Absent,
    /// There, but not a file to trust: a link, a FIFO or device, or one another user can write.
    Refused,
    Text(String),
}

impl Stamp {
    fn text(self) -> Option<String> {
        match self {
            Stamp::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// Read a stamp without ever blocking: a worker can plant a FIFO at its path, and the open and
/// read of one wait for a writer. The kind and owner are those of the file opened, not of a path
/// that can change between a check and the read. With `private`, a file the current user does not
/// own, or that anyone else can write, is refused too.
#[allow(unsafe_code)]
fn read_stamp(path: &Path, private: bool) -> Stamp {
    read_stamp_as(path, private, unsafe { libc::geteuid() })
}

/// The most a stamp may hold: a hash, a path and a few folder names. A longer one is refused, not
/// cut, since a cut stamp could still pass for a current one.
const STAMP_CAP: u64 = 64 * 1024;

/// What a worker launch writes where main has no stamp. A worktree run reads it as no stamp.
pub const NO_STAMP: &str = "none\n";

/// `read_stamp` for the user `uid`. The owner and mode checks only catch a file another user left:
/// a worker runs as the lead and can set any mode, so where main's stamp lives is the control.
fn read_stamp_as(path: &Path, private: bool, uid: u32) -> Stamp {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let opened = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path);
    let mut file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Stamp::Absent,
        Err(_) => return Stamp::Refused,
    };
    let Ok(meta) = file.metadata() else {
        return Stamp::Refused;
    };
    // The sandbox of a worker binds /dev/null over a denied path that does not exist, so a device
    // there is a missing stamp. A worker cannot make a device node.
    if std::os::unix::fs::FileTypeExt::is_char_device(&meta.file_type()) {
        return Stamp::Absent;
    }
    let foreign = private && (meta.uid() != uid || meta.mode() & 0o022 != 0);
    let mut text = String::new();
    if !meta.is_file()
        || foreign
        || (&mut file)
            .take(STAMP_CAP + 1)
            .read_to_string(&mut text)
            .is_err()
        || text.len() as u64 > STAMP_CAP
    {
        return Stamp::Refused;
    }
    Stamp::Text(text)
}

/// Replace each of `top`'s folders with a clone of main's. All are cloned before any is replaced.
fn clone_all(
    main: &Path,
    top: &Path,
    mark: &dyn Fn() -> Result<(), String>,
    dirs: &[String],
    cloner: Cloner,
) -> io::Result<()> {
    let done = clone_then_swap(main, top, mark, dirs, cloner);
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
    mark: &dyn Fn() -> Result<(), String>,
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
    mark().map_err(io::Error::other)?;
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

/// How long a gate waits for another run's lock before it refuses.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Lock a tree's git directory, `kind` being `LOCK_EX` for the run that changes the tree's folders
/// and `LOCK_SH` for one that clones them. Held until the returned file drops. The lock is on the
/// directory itself, so there is no lock file to plant.
#[allow(unsafe_code)]
fn lock(git_dir: &Path, kind: libc::c_int, wait: bool) -> Result<fs::File, String> {
    let held = fs::File::open(git_dir).and_then(|dir| {
        let take = || match unsafe { libc::flock(dir.as_raw_fd(), kind | libc::LOCK_NB) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        };
        // Anything that opens the folder can hold its lock, so a wait is never silent and never
        // endless: a sandboxed worker can hold the lock of main's git directory.
        let (start, mut told) = (std::time::Instant::now(), false);
        loop {
            match take() {
                Err(error)
                    if wait
                        && error.kind() == io::ErrorKind::WouldBlock
                        && start.elapsed() < LOCK_WAIT =>
                {
                    if !std::mem::replace(&mut told, true) {
                        eprintln!(
                            "waiting for the lock on {}, which another process holds",
                            git_dir.display()
                        );
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                done => return done.map(|()| dir),
            }
        }
    });
    held.map_err(|error| {
        let waited = if wait && error.kind() == io::ErrorKind::WouldBlock {
            format!(
                ", still held after {} s (an install that takes minutes may hold it: retry)",
                LOCK_WAIT.as_secs()
            )
        } else {
            String::new()
        };
        format!(
            "cannot lock {}, which another ensure-deps may hold{waited}: {error}",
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
    // Not current_exe(): a git hook runs a temporary copy that is gone by the time this is read.
    format!(
        "{why}. Close the worker session in {}, read the diff of the lockfiles ({}), .claude/project.env and the package manifests, then run in that directory, with nothing uncommitted or untracked there (`git stash push -u -m <tag>` first, `git stash apply <sha>` after, the <sha> from `git stash list --format='%H %gs'`):\n  .claude/bin/claude-hooks ensure-deps --install {}\nwhich runs: {}",
        top.display(),
        config.get(KEYS[0]),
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
        // In `<rev>:./x` git reads `./` as relative to a work tree, which the store has none of.
        let spec = format!("{head}:{}", path.strip_prefix("./").unwrap_or(&path));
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
    let mut run = crate::sandbox::command("bash");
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

fn sync(
    top: &Path,
    config: &Config,
    mode: Mode,
    cloner: Cloner,
    state_dir: &Path,
) -> Result<(), String> {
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
    // Main's stamp is what the lead's unsandboxed gates trust, so it is kept in the lead's state
    // directory, which a worker's sandbox cannot write. A worktree's own lives in its git directory.
    let is_main = git_dir == top.join(".git");
    let main_stamp = state_dir.join("deps-stamp");
    let stamp = if is_main {
        if state_dir.as_os_str().is_empty() {
            return Err("no state directory for main's deps-stamp: set AGENT_WORK or HOME".into());
        }
        fs::create_dir_all(state_dir)
            .map_err(|error| format!("{}: {error}", state_dir.display()))?;
        main_stamp.clone()
    } else {
        git_dir.join("deps-stamp")
    };
    let made_for = |stamp: &Path| read_stamp(stamp, is_main).text();
    // Stamped as read here, before any check or install: after a later change, the next run
    // installs again.
    let wanted = state(top, config);
    let header = if is_main {
        keyed(&wanted, top)
    } else {
        wanted.clone()
    };
    if !matches!(mode, Mode::Install(_)) {
        let current = made_for(&stamp).is_some_and(|text| {
            let mut lines = text.lines();
            lines.next() == Some(&header) && lines.all(|dir| top.join(dir).is_dir())
        });
        if current {
            return Ok(());
        }
    }
    let put = |text: &str| {
        let write = if is_main {
            write_main_stamp
        } else {
            write_stamp
        };
        write(&stamp, text).map_err(|error| format!("{}: {error}", stamp.display()))
    };
    let record = || {
        let mut text = format!("{header}\n");
        for dir in dirs.iter().filter(|dir| top.join(dir).is_dir()) {
            text += &format!("{dir}\n");
        }
        put(&text)
    };

    let command = config.get(KEYS[2]);
    let mut differs = false;
    let place = anchor(top)?;
    if matches!(mode, Mode::Install(Some(_))) && !matches!(place, Some((_, Some(_)))) {
        return Err("a commit id is for a .worktrees tree, which this is not".into());
    }
    if let Some((main, Some(_))) = place {
        if let Mode::Install(head) = mode {
            let read = match head {
                Some(head) => as_committed(&main, top, config, head),
                None => Err("in a .worktrees tree, --install must name the commit".to_owned()),
            };
            // The stamp's state was read first: it must still be that of the files just checked.
            let checked = read.and_then(|()| {
                if state(top, config) == wanted {
                    Ok(())
                } else {
                    Err("the lockfiles changed while they were checked".to_owned())
                }
            });
            // What the worker left in the folders is no commit's: the install starts from none.
            // The old stamp must not stand over a half-cleared folder: every folder is checked
            // and the `installing` stamp written before the first is removed. With no install
            // command the run ends below without an install or a stamp to replace it, so an
            // `installing` stamp written here would stay for good.
            checked
                .and_then(|()| dirs.iter().try_for_each(|dir| check_folder(top, dir)))
                .and_then(|()| {
                    if command.is_empty() {
                        return Ok(());
                    }
                    put("installing\n")
                })
                .and_then(|()| {
                    dirs.iter().try_for_each(|dir| {
                        clear(&top.join(dir)).map_err(|error| format!("{dir}: {error}"))
                    })
                })
                .map_err(|why| unread(top, config, &why))?;
        } else if matches_main(top, config, &main)? {
            // Main's own run, which changes the folders, holds its tree exclusively.
            let _source = lock(&main.join(".git"), libc::LOCK_SH, wait)?;
            // No stamp means main was installed by hand, which is trusted, unless the old one in
            // main's git directory is still there: it is never read, but its being there means
            // main was last stamped before this place existed, so it may be half made or stale.
            // A stamp that is there but refused is not trusted either: it counts as behind.
            let old = main.join(".git/deps-stamp").symlink_metadata().is_ok();
            let behind = if state_dir.as_os_str().is_empty() {
                true
            } else {
                match read_stamp(&main_stamp, true) {
                    Stamp::Absent => old,
                    Stamp::Text(text) if text == NO_STAMP => old,
                    Stamp::Refused => true,
                    Stamp::Text(text) => text.lines().next() != Some(&keyed(&wanted, &main)),
                }
            };
            let mark = || put("installing\n");
            if !behind && clone_all(&main, top, &mark, &dirs, cloner).is_ok() {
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
    put("installing\n")?;
    install(top, &command)?;
    record()
}

/// Make the dependency folders of the current directory's tree match its lockfiles.
pub(crate) fn ensure(config: &Config, mode: Mode) -> Result<(), String> {
    if !lazy(config) {
        return Ok(());
    }
    let top = git(".", &["rev-parse", "--show-toplevel"]).ok_or("not in a git work tree")?;
    // Empty where HOME is unset: main's stamp is then neither written nor trusted.
    let state = agent_work(&top).unwrap_or_default();
    sync(Path::new(&top), config, mode, clone_folder, &state)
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
    if let Err(reason) = ensure(&Config::load_main("."), mode) {
        eprintln!("ensure-deps: {reason}");
        exit(1)
    }
}

#[cfg(test)]
#[path = "ensure_deps_test.rs"]
mod tests;
