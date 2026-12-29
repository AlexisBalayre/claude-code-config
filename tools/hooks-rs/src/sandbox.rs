//! Where `verify` runs the branch's own code: `sandbox-exec` on macOS, `bwrap` on Linux. That
//! code reads no home folder, temp folder or state directory but what `enter` reopens, and writes
//! only the checkout, its build directory and a scratch folder of the run. The network is open,
//! but where `VERIFY_ALLOWED_DOMAINS` lists the hosts the code reaches: see `net`.
// setsid, the descriptor flags and signal forwarding have no safe std form.
#![allow(unsafe_code)]
use crate::common::{
    agent_work, anchor_here, git, main_pin, refuse_worktree_config, same_place, Config,
};
use crate::net;
use crate::worker_launch::denied_reads;
use crate::worker_merge::fresh_dir;
use std::collections::{BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const KEY: &str = "VERIFY_SANDBOX";
/// Names the sandbox tool in place of the system's, for the tests. The canaries judge whatever
/// it names, so it cannot pass for a sandbox without being one.
const TOOL: &str = "VERIFY_SANDBOX_TOOL";
/// Carries the caller's `PATH` to the branch's commands, past `trust_path`.
const GATE_PATH: &str = "VERIFY_GATE_PATH";
const NAME: &str = if cfg!(target_os = "macos") {
    "seatbelt"
} else {
    "bwrap"
};

/// What the branch's code takes of this run's environment. Anything else, tokens included, stays
/// out.
const KEPT_ENV: [&str; 18] = [
    "PATH",
    "TERM",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "USER",
    "LOGNAME",
    "SHELL",
    "TZ",
    "CI",
    "NO_COLOR",
    "CARGO_TERM_COLOR",
    "CARGO_TARGET_DIR",
    "RUSTUP_TOOLCHAIN",
    "DEVELOPER_DIR",
    "SDKROOT",
    "GATE_LOCK_HELD",
    "GATE_SLOT",
];

struct Active {
    name: &'static str,
    /// The words that go before a command, none when this run adds no sandbox.
    prefix: Vec<String>,
    /// The folders of the run, which go with it.
    folders: Vec<PathBuf>,
}

static ACTIVE: OnceLock<Active> = OnceLock::new();

/// The relay's port in bwrap's network namespace, which the run has to itself.
const RELAY_PORT: u16 = 47128;
/// Stands in the words for the masks of the host's unix sockets, followed by the folder of the
/// proxy's own, which stays.
const SOCKETS: &str = "@sockets=";

/// What the code reaches of the network where the project lists its hosts: the proxy alone.
struct Net {
    /// The proxy's port: this machine's on macOS, the relay's inside bwrap on Linux.
    port: u16,
    /// This binary, which relays and probes inside the sandbox.
    exe: PathBuf,
    /// The folder of the proxy's unix socket, on Linux.
    proxy: Option<PathBuf>,
    /// The run's scratch folder, whose unix sockets alone the code reaches on macOS.
    scratch: PathBuf,
    /// What the proxy asks of a caller.
    secret: String,
}

/// The paths a sandbox is built from, each resolved.
struct Rules {
    /// Unreadable, but for what `open` names below them.
    closed: Vec<PathBuf>,
    open: Vec<PathBuf>,
    writable: Vec<PathBuf>,
    /// Never writable, though a writable folder holds them.
    locked: Vec<PathBuf>,
    /// Unreadable whatever `open` says.
    hidden: Vec<PathBuf>,
    /// Set where the network is closed to all but listed hosts.
    net: Option<Net>,
}

fn real(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(real)
}

/// Whether the absolute `path` goes through one of `roots`, folders a branch writes: as named,
/// or at any link on the way to where it leads, which may not exist.
fn under(path: &Path, roots: &[PathBuf]) -> bool {
    let roots: Vec<PathBuf> = roots
        .iter()
        .flat_map(|root| [root.clone(), real(root)])
        .collect();
    walk(path, |at, _| {
        // Resolved too: that gives the name the disk holds, on one that folds case.
        let led = real(at);
        roots
            .iter()
            .any(|root| at.starts_with(root) || led.starts_with(root))
    })
}

/// Whether the absolute `path` goes through a link kept below one of `roots`, folders a branch
/// writes or an earlier run wrote: that link leads wherever its writer chose.
fn linked(path: &Path, roots: &[PathBuf]) -> bool {
    let roots: Vec<PathBuf> = roots.iter().map(real).collect();
    walk(path, |at, link| {
        let (true, Some(parent), Some(name)) = (link, at.parent(), at.file_name()) else {
            return false;
        };
        let here = real(parent).join(name);
        roots
            .iter()
            .any(|root| here.starts_with(root) && here != *root)
    })
}

/// Go through the absolute `path`, following links, until `stop` takes one of its steps, which it
/// is told to be a link or not.
fn walk(path: &Path, mut stop: impl FnMut(&Path, bool) -> bool) -> bool {
    let parts = |path: &Path| {
        let parts = path.components().rev();
        parts
            .map(|part| part.as_os_str().to_owned())
            .collect::<Vec<_>>()
    };
    let mut rest = parts(path);
    let mut at = PathBuf::new();
    let mut links = 0;
    while let Some(part) = rest.pop() {
        if part == ".." {
            at.pop();
        } else {
            at.push(part);
        }
        let link = std::fs::read_link(&at);
        if stop(&at, link.is_ok()) {
            return true;
        }
        if let Ok(target) = link {
            links += 1;
            // A loop of links is nothing to run or open.
            if links > 40 {
                return true;
            }
            at.pop();
            rest.extend(parts(&target));
        }
    }
    false
}

fn read(file: PathBuf) -> Option<String> {
    std::fs::read_to_string(file).ok()
}

/// The git directory `tree`'s repository shares among its worktrees, read from git's files.
fn common_dir(tree: &Path) -> PathBuf {
    let dotgit = tree.join(".git");
    let git_dir = read(dotgit.clone())
        .and_then(|text| Some(tree.join(text.strip_prefix("gitdir: ")?.trim_end())))
        .unwrap_or(dotgit);
    let common = read(git_dir.join("commondir"))
        .map_or_else(|| git_dir.clone(), |dir| git_dir.join(dir.trim_end()));
    real(common)
}

/// The main checkout of `tree`'s repository and its worktrees, wherever kept, read from git's
/// files: no `git` on `PATH` is trusted yet.
fn checkouts(tree: &Path) -> Vec<PathBuf> {
    let common = common_dir(tree);
    let main = common.parent().filter(|_| common.ends_with(".git"));
    let entries = std::fs::read_dir(common.join("worktrees"));
    let others = entries.into_iter().flatten().flatten().filter_map(|entry| {
        let dotgit = entry
            .path()
            .join(read(entry.path().join("gitdir"))?.trim_end());
        dotgit.parent().map(Path::to_path_buf)
    });
    main.map(Path::to_path_buf)
        .into_iter()
        .chain(others)
        .collect()
}

/// Whether `tree`'s own `.git` file names an admin dir that names it back. A worker can add an
/// entry to `.git/worktrees` that names any folder.
fn points_back(tree: &Path) -> bool {
    admin_of(tree).is_some()
}

/// The admin dir of the worktree at `tree`, where that dir names `tree` back.
fn admin_of(tree: &Path) -> Option<PathBuf> {
    let dotgit = tree.join(".git");
    let text = read(dotgit.clone())?;
    let admin = tree.join(text.strip_prefix("gitdir: ")?.trim_end());
    let back = read(admin.join("gitdir"))?;
    (real(admin.join(back.trim_end())) == real(&dotgit)).then(|| real(admin))
}

/// The checkout around `dir`: the outermost folder that holds `.git` and either a profile or is
/// a linked worktree, else the outermost that holds `.git`. The outermost, since a planted
/// repository may bring its own profile; a branch may delete the checkout's.
fn checkout_above(dir: &Path) -> Option<&Path> {
    let outer = dir.ancestors().filter(|dir| ours(dir)).last();
    outer.or_else(|| {
        dir.ancestors()
            .filter(|dir| dir.join(".git").exists())
            .last()
    })
}

/// Whether `dir` holds `.git` and either a profile or is a linked worktree.
fn ours(dir: &Path) -> bool {
    dir.join(".git").exists() && (dir.join(".claude/project.env").exists() || points_back(dir))
}

/// Keep on `PATH` only what a command of this run may come from: no relative entry, and nothing
/// the branch writes. The branch's commands get the whole one back.
pub fn trust_path() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // `verify <commit id>` runs itself again with `PATH` already cut down.
    if std::env::var_os(GATE_PATH).is_none() {
        std::env::set_var(GATE_PATH, &path);
    }
    let main = anchor_here().ok().flatten().map(|(main, _)| main);
    let target = std::env::var_os("CARGO_TARGET_DIR").filter(|dir| !dir.is_empty());
    // The tree under test, which may be a worktree kept outside the main checkout.
    let cwd = std::env::current_dir().unwrap_or_default();
    // Every one: the code can plant a `.git` further down.
    let trees = cwd.ancestors().filter(|dir| dir.join(".git").exists());
    let written: Vec<PathBuf> = main
        .into_iter()
        .chain(trees.flat_map(|tree| checkouts(tree).into_iter().chain([tree.to_path_buf()])))
        .chain(target.map(PathBuf::from).filter(|dir| dir.is_absolute()))
        .collect();
    let trusted: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|entry| entry.is_absolute() && !under(entry, &written))
        .collect();
    // An empty PATH means the current folder, which the branch writes.
    if trusted.is_empty() {
        eprintln!("verify: red: no entry of PATH lies outside what a branch writes; look for a planted .git in or above this folder");
        exit(1);
    }
    if let Ok(trusted) = std::env::join_paths(trusted) {
        std::env::set_var("PATH", trusted);
    }
}

/// Stop where git takes, for this folder, a repository other than the one of the checkout around
/// it. A step can leave one below a checkout, and its config names programs git runs.
pub fn refuse_planted() {
    let cwd = std::env::current_dir().unwrap_or_default();
    // The shell's `PWD` keeps the links the path went through. One that leaves the checkout that
    // holds it hides that checkout from the folder's own ancestors.
    let pwd = std::env::var_os("PWD").map(PathBuf::from);
    let pwd = pwd.filter(|pwd| pwd.is_absolute() && same_place(pwd, &cwd));
    // `.worktrees` may itself be a link, as `anchor_here` allows: what it leads to counts only
    // where it shares the repository.
    let holds = |left: &Path| {
        cwd.starts_with(real(left))
            || cwd.starts_with(real(left.join(".worktrees")))
                && checkout_above(&cwd).is_some_and(|own| common_dir(own) == common_dir(left))
    };
    // Each link on the way, those of a link's target too, held by what its folder resolves to:
    // an earlier link may have left the textual ancestors behind. A plain repository's link into a
    // checkout of ours is no way out of one: a home folder of dotfiles holds such links.
    let reached = checkout_above(&cwd).is_some_and(ours);
    let mut left = None;
    if let Some(pwd) = &pwd {
        walk(pwd, |at, link| {
            if let (true, Some(parent)) = (link, at.parent()) {
                left = checkout_above(&real(parent))
                    .filter(|left| !holds(left) && (ours(left) || !reached))
                    .map(Path::to_path_buf);
            }
            left.is_some()
        });
    }
    if let Some(left) = left {
        eprintln!(
            "verify: red: this folder is reached through a link that leaves the checkout {}: run verify from the checkout.",
            left.display()
        );
        exit(1);
    }
    let Some(outer) = checkout_above(&cwd) else {
        return;
    };
    let common = common_dir(outer);
    // A `.git` folder can still hold a `commondir` a step wrote, which `main_pin` refuses. A
    // `.git` file is not pinned, and a folder it names below the common dir holds the config git
    // reads per worktree.
    let checked = if outer.join(".git").is_dir() {
        main_pin(outer).map(drop)
    } else {
        refuse_worktree_config(&common)
    };
    if let Err(reason) = checked {
        eprintln!("verify: red: {reason}");
        exit(1);
    }
    // A submodule has a common dir of its own, with a config a worker writes.
    for (flag, shared) in [("--git-dir", false), ("--git-common-dir", true)] {
        // Not this run's pin: what git finds here by itself.
        let out = Command::new("git")
            .args(["rev-parse", "--path-format=absolute", flag])
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .output();
        let Some(out) = out.ok().filter(|out| out.status.success()) else {
            eprintln!(
                "verify: red: git finds no repository for this folder, though {} holds one",
                outer.display()
            );
            exit(1);
        };
        let found = String::from_utf8_lossy(&out.stdout);
        let found = Path::new(found.trim_end_matches('\n'));
        let found = real(found);
        if !found.starts_with(&common) || (shared && found != common) {
            eprintln!(
                "verify: red: git takes {} as this folder's repository, not the one of {}: delete it if a run left it there, or run verify from the checkout.",
                found.display(),
                outer.display()
            );
            exit(1);
        }
    }
}

/// The `PATH` of the branch's commands.
fn gate_path() -> OsString {
    std::env::var_os(GATE_PATH)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default()
}

/// The words that give a command with no sandbox the caller's `PATH` back, and no `GATE_PATH`
/// for a `verify` it runs to take over its own.
fn unsandboxed() -> Vec<String> {
    let path = format!("PATH={}", gate_path().to_string_lossy());
    ["/usr/bin/env", "-u", GATE_PATH, &path]
        .map(String::from)
        .to_vec()
}

/// A new folder only this user reads, directly under /tmp: a unix socket's path below it must fit
/// in 103 bytes.
fn scratch_dir(prefix: &str) -> Result<PathBuf, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let dir = real("/tmp").join(format!("{prefix}-{}-{nanos}", std::process::id()));
    fresh_dir(&dir)?;
    Ok(dir)
}

/// Give this user every folder of `dir` again, following no link.
fn open_up(dir: &Path) {
    if !dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        open_up(&entry.path());
    }
}

/// Delete `dir`, with the folders a tool left read-only, as Go does its module cache.
fn remove(dir: &Path) -> std::io::Result<()> {
    std::fs::remove_dir_all(dir).or_else(|_| {
        open_up(dir);
        std::fs::remove_dir_all(dir)
    })
}

/// Delete the scratch folders of runs a signal ended before `leave`. No run lasts a day.
fn sweep(root: &Path) {
    let old = |entry: &std::fs::DirEntry| {
        let changed = entry.metadata().and_then(|meta| meta.modified());
        changed.is_ok_and(|at| at.elapsed().is_ok_and(|age| age.as_secs() > 86_400))
    };
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with("chv-") && old(&entry) {
            let _ = remove(&entry.path());
        }
    }
}

fn rustup_home() -> Option<PathBuf> {
    std::env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".rustup")))
}

/// Where `path`, which is to be reopened, leads. Nothing where it goes through a link of `links`,
/// and a word on it where that leaves something closed.
fn reopened(path: PathBuf, closed: &[PathBuf], links: &[PathBuf]) -> Option<PathBuf> {
    if !linked(&path, links) {
        return Some(real(path));
    }
    let target = real(&path);
    if target.exists() && closed.iter().any(|root| target.starts_with(root)) {
        eprintln!(
            "verify: {} goes through a link of a checkout, so it is not reopened: name {} in VERIFY_ALLOWED_READS.",
            path.display(),
            target.display()
        );
    }
    None
}

/// The toolchain folders of `PATH` that lie in a closed folder. A `bin` brings its `lib`,
/// `libexec` and `include`, never its parent, which may hold credentials.
fn toolchain(
    path: &OsStr,
    closed: &[PathBuf],
    branches: &[PathBuf],
    links: &[PathBuf],
) -> Vec<PathBuf> {
    let mut open = Vec::new();
    for entry in std::env::split_paths(path).filter(|entry| entry.is_absolute()) {
        // A link a branch commits there would name what gets reopened.
        if under(&entry, branches) {
            continue;
        }
        let Some(entry) = reopened(entry, closed, links) else {
            continue;
        };
        // A folder that holds a closed one would reopen it whole.
        if !closed.iter().any(|root| entry.starts_with(root))
            || closed.iter().any(|root| root.starts_with(&entry))
        {
            continue;
        }
        if entry.ends_with("bin") {
            if let Some(parent) = entry.parent() {
                let beside = ["lib", "libexec", "include"].map(|name| parent.join(name));
                // `bwrap` binds what a linked one leads to.
                let unlinked = |dir: &PathBuf| reopened(dir.clone(), closed, links).is_some();
                open.extend(beside.into_iter().filter(unlinked));
            }
        }
        open.push(entry);
    }
    open
}

/// Whether `name` is one a worker's sandbox hides: env and credential files.
fn secret_name(name: &str) -> bool {
    name.starts_with(".env")
        || name.starts_with("secrets.env")
        || name.starts_with("credentials")
        || (name.starts_with("secrets.") && name.ends_with(".env"))
}

/// The entries of `folder`, none of them followed. A folder of this user's that cannot be read
/// or searched is an error, since the code could open it up; another user's is shut to it too.
/// So is what a sandbox around this run denies, which fails with `EPERM`, where a mode the code
/// could change back fails with `EACCES`.
fn entries(folder: &Path) -> Result<Vec<(OsString, Metadata)>, String> {
    let passed = |error: &std::io::Error| {
        error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::EPERM)
    };
    let list = || -> std::io::Result<Vec<(OsString, Metadata)>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            match entry.metadata() {
                Ok(meta) => found.push((entry.file_name(), meta)),
                Err(error) if passed(&error) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(found)
    };
    list().or_else(|error| {
        // SAFETY: getuid cannot fail.
        let user = unsafe { libc::getuid() };
        let others = folder
            .symlink_metadata()
            .is_ok_and(|meta| meta.uid() != user);
        if others || passed(&error) {
            return Ok(Vec::new());
        }
        Err(format!(
            "{} cannot be searched for secrets: {error}",
            folder.display()
        ))
    })
}

/// The secrets of a live checkout, which are the files of such a name that git does not track,
/// and the other worktrees under a main checkout. A tree `verify` checked out itself holds none.
/// A tree in `whole` is hidden already, and nothing in it gets a rule of its own.
fn live_secrets(checkout: &Path, deps: &str, whole: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    // Not git's list of the rest: it leaves out nested repositories and unreadable folders.
    let listed = git(checkout, &["ls-files", "-z", "--cached"])
        .ok_or("git cannot list this tree's tracked files")?;
    let tracked: HashSet<&Path> = listed.split('\0').map(Path::new).collect();
    let mut hidden = vec![checkout.join(".worktrees")];
    // A folder, and whether it lies in one with a secret's name.
    let mut folders = vec![(PathBuf::new(), false)];
    while let Some((folder, within)) = folders.pop() {
        for (name, meta) in entries(&checkout.join(&folder))? {
            if folder.as_os_str().is_empty() && (name == ".git" || name == ".worktrees") {
                continue;
            }
            let path = folder.join(&name);
            let secret = within || secret_name(&name.to_string_lossy());
            if !meta.is_dir() {
                if secret && !tracked.contains(path.as_path()) {
                    hidden.push(checkout.join(path));
                }
            // Packages and build outputs name files `credentials*` that hold no secret.
            } else if !["node_modules", "target", "site-packages"]
                .iter()
                .any(|skipped| name == *skipped)
                && !deps.split_whitespace().any(|dir| path == Path::new(dir))
                && !whole.contains(&checkout.join(&path))
            {
                folders.push((path, secret));
            }
        }
    }
    // A link hides its target too, where that is the checkout's own: bwrap mounts over no link.
    let targets: Vec<PathBuf> = hidden
        .iter()
        .map(real)
        .filter(|target| target.starts_with(checkout) && !hidden.contains(target))
        .collect();
    hidden.extend(targets);
    Ok(hidden)
}

/// Make `dir`, a folder the branch writes and this run also reaches outside the sandbox. A link
/// there, or on the way there below the checkout, may be the branch's and lead anywhere.
fn own_dir(dir: &Path, checkout: &Path) -> Result<PathBuf, String> {
    // A trailing slash would make the check follow the link.
    let dir: PathBuf = dir.components().collect();
    let planted = dir
        .ancestors()
        .take_while(|path| *path == dir || path.starts_with(checkout))
        .find(|path| path.symlink_metadata().is_ok_and(|meta| !meta.is_dir()));
    if let Some(path) = planted {
        return Err(format!("{} is a link or a file: delete it", path.display()));
    }
    let _ = std::fs::create_dir_all(&dir);
    Ok(real(dir))
}

/// The branch's `CARGO_HOME`: kept beside the build directory, since a new one each run would
/// build every dependency again. What could make a later run's cargo run something else goes.
fn cargo_home(
    checkout: &Path,
    main: Option<&Path>,
    target: Option<&Path>,
    scratch: &Path,
) -> Result<PathBuf, String> {
    let branches: Vec<PathBuf> = main
        .into_iter()
        .chain([checkout])
        .map(Path::to_path_buf)
        .collect();
    let kept = target
        .and_then(Path::parent)
        // In a checkout it would leave the tree dirty.
        .filter(|dir| dir.is_absolute() && !under(dir, &branches))
        .map(|dir| dir.join("verify-cargo-home"))
        .or_else(|| Some(agent_work(checkout.to_str()?)?.join("verify-cargo-home")));
    let dir = match kept.map(|dir| own_dir(&dir, checkout)).transpose()? {
        Some(dir) if dir.is_dir() => dir,
        _ => own_dir(&scratch.join("cargo"), checkout)?,
    };
    for name in ["config", "config.toml", "env", "bin"] {
        let path = dir.join(name);
        let _ = std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir_all(&path));
        let left = path.symlink_metadata();
        if !left.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) {
            return Err(format!("{} cannot be removed: delete it", path.display()));
        }
    }
    Ok(dir)
}

/// Where tools keep what an install in a live checkout points into, such as uv's Pythons: the
/// run's `HOME` goes with the run.
fn data_home(checkout: &Path, scratch: &Path) -> Result<PathBuf, String> {
    let kept = checkout
        .to_str()
        .and_then(agent_work)
        .and_then(|work| own_dir(&work.join("verify-data"), checkout).ok())
        .filter(|dir| dir.is_dir());
    match kept {
        Some(dir) => Ok(dir),
        None => own_dir(&scratch.join("data"), checkout),
    }
}

/// The closed places name resolution reads: systemd's resolver, and where `link`, which is
/// /etc/resolv.conf, leads.
fn resolvers(link: &Path) -> [PathBuf; 2] {
    [PathBuf::from("/run/systemd/resolve"), real(link)]
}

#[allow(clippy::too_many_arguments)]
fn rules(
    checkout: &Path,
    git_dirs: &[PathBuf],
    main: Option<&Path>,
    live: bool,
    // The run's own folders, which the code writes.
    own: &[&Path],
    reads: &str,
    deps: &str,
    // Whether a host list closes the network.
    listed: bool,
) -> Result<Rules, String> {
    let system: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/Users",
            "/private/tmp",
            "/private/var/tmp",
            "/private/var/folders",
            "/Volumes",
        ]
    } else {
        &[
            "/home", "/root", "/tmp", "/var/tmp", "/run", "/media", "/mnt",
        ]
    };
    // Where daemons keep sockets, though /proc/net/unix masks those it lists.
    let daemons: &[&str] = match listed && cfg!(target_os = "linux") {
        true => &["/var", "/srv"],
        false => &[],
    };
    let checkout = real(checkout);
    let state = checkout.to_str().and_then(agent_work).map(real);
    // The main checkout may sit outside them, with env files no run reads.
    let mut closed: Vec<PathBuf> = system
        .iter()
        .chain(daemons)
        .map(real)
        .chain(home())
        .chain(state)
        .chain(main.map(real))
        .collect();
    // Every other worktree, wherever kept: other branches write them. `.git` is writable to a
    // worker, so an entry counts only where the folder points back, and never for a folder that
    // holds this checkout or the main one.
    let main = main.map(real);
    let held: Vec<&PathBuf> = [Some(&checkout), main.as_ref()]
        .into_iter()
        .flatten()
        .collect();
    let mut others: Vec<PathBuf> = held
        .iter()
        .flat_map(|tree| checkouts(tree))
        .map(real)
        .filter(|tree| points_back(tree) && !held.iter().any(|ours| ours.starts_with(tree)))
        .collect();
    others.sort();
    others.dedup();
    // One inside the checkout is hidden: what is closed there is reopened with the checkout.
    let (inside, outside): (Vec<PathBuf>, Vec<PathBuf>) = others
        .iter()
        .cloned()
        .partition(|tree| tree.starts_with(&checkout));
    closed.extend(outside);
    closed.sort();
    closed.dedup();
    let mut writable = vec![checkout.clone()];
    writable.extend(own.iter().map(|dir| dir.to_path_buf()));
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR").filter(|dir| !dir.is_empty()) {
        writable.push(own_dir(&checkout.join(target), &checkout)?);
    }
    let mut branches = writable.clone();
    branches.extend(main.as_ref().map(|main| main.join(".worktrees")));
    branches.extend(others);
    // An earlier run in the main checkout may have left a link anywhere in it.
    let links: Vec<PathBuf> = branches.iter().cloned().chain(main).collect();
    let mut open = toolchain(&gate_path(), &closed, &branches, &links);
    if cfg!(target_os = "linux") {
        open.extend(resolvers(Path::new("/etc/resolv.conf")));
    }
    open.extend(rustup_home().map(real));
    open.extend(git_dirs.iter().map(real));
    open.extend(
        reads
            .split_whitespace()
            .filter_map(|path| reopened(checkout.join(from_home(path)), &closed, &links)),
    );
    let mut locked = vec![checkout.join(".git")];
    locked.extend(git_dirs.iter().map(real));
    // A glob names files of a checkout, which `live_secrets` finds, or folders listed by name too.
    let mut hidden: Vec<PathBuf> = denied_reads()?
        .iter()
        .filter(|path| !path.contains('*'))
        .map(|path| expand(path))
        .collect();
    // `live_secrets` hides `.worktrees` whole.
    let kept = checkout.join(".worktrees");
    let whole: Vec<PathBuf> = inside
        .into_iter()
        .filter(|tree| !tree.starts_with(&kept))
        .collect();
    hidden.extend(whole.iter().cloned());
    if live {
        // A link here would reopen what it leads to, and an absent folder would stay writable.
        locked.push(own_dir(&checkout.join(".claude"), &checkout)?);
        hidden.extend(live_secrets(&checkout, deps, &whole)?);
    }
    Ok(Rules {
        closed,
        open,
        writable,
        locked,
        hidden,
        net: None,
    })
}

/// Close what `rules` leaves of the network but the proxy of `net`.
fn restrict(rules: &mut Rules, net: Net) {
    if cfg!(target_os = "linux") {
        // systemd's resolver keeps its sockets there, which would answer for any name.
        let resolving = resolvers(Path::new("/etc/resolv.conf"));
        rules.open.retain(|path| !resolving.contains(path));
    }
    rules.open.push(net.exe.clone());
    rules.open.extend(net.proxy.clone());
    rules.net = Some(net);
}

/// `path` with a leading `~/` taken from the home folder.
fn from_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), home()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

fn expand(path: &str) -> PathBuf {
    real(from_home(path))
}

/// `path` as a string of a seatbelt profile.
fn quoted(path: &Path) -> String {
    let text = path.to_string_lossy();
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The seatbelt profile. It starts open and denies: a later rule wins over an earlier one.
fn profile(rules: &Rules) -> String {
    let subpaths = |paths: &[PathBuf]| {
        paths.iter().fold(String::new(), |text, path| {
            text + " (subpath " + &quoted(path) + ")"
        })
    };
    let mut text = String::from(
        "(version 1)
(allow default)
(deny appleevent-send)
(deny lsopen)
(deny job-creation)
(deny mach-lookup)
(allow mach-lookup
 (global-name \"com.apple.system.opendirectoryd.libinfo\")
 (global-name \"com.apple.system.opendirectoryd.membership\")
 (global-name \"com.apple.system.notification_center\")
 (global-name \"com.apple.system.logger\")
 (global-name \"com.apple.SystemConfiguration.configd\")
 (global-name \"com.apple.SystemConfiguration.DNSConfiguration\"))
(deny signal)
(allow signal (target same-sandbox))
(deny process-info*)
(allow process-info* (target same-sandbox))
(deny sysctl-read (sysctl-name-prefix \"kern.procargs\"))
(deny file-write*)
(allow file-write* (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/ptmx\")
 (literal \"/dev/dtracehelper\") (regex #\"^/dev/ttys[0-9]+$\") (regex #\"^/dev/fd/[0-9]+$\"))
(allow pseudo-tty)
(deny file-read-data file-write* (require-all (regex #\"^/dev/ttys[0-9]+$\")
 (require-not (extension \"com.apple.sandbox.pty\"))))
(deny file-link file-clone)
",
    );
    text += &format!(
        "(allow file-write* file-link file-clone{})\n",
        subpaths(&rules.writable)
    );
    // Data alone: a path below a closed folder is still walked and resolved.
    text += &format!(
        "(deny file-read-data file-read-xattr{})\n",
        subpaths(&rules.closed)
    );
    let reopened: Vec<PathBuf> = rules.open.iter().chain(&rules.writable).cloned().collect();
    text += &format!(
        "(allow file-read-data file-read-xattr{})\n",
        subpaths(&reopened)
    );
    if !rules.hidden.is_empty() {
        text += &format!(
            "(deny file-read-data file-read-xattr file-link file-clone file-write*{})\n",
            subpaths(&rules.hidden)
        );
    }
    if !rules.locked.is_empty() {
        text += &format!(
            "(deny file-write* file-link file-clone{})\n",
            subpaths(&rules.locked)
        );
    }
    // A writable folder moved or removed could come back as a link, which a later run would follow,
    // or as a checkout with its own .git.
    let roots = rules.writable.iter().fold(String::new(), |text, path| {
        text + " (literal " + &quoted(path) + ")"
    });
    text += &format!("(deny file-write-unlink{roots})\n");
    // Moving or cloning a folder above a denied path would give it a name no rule knows.
    let above = above(rules);
    if !above.is_empty() {
        let above = above.iter().fold(String::new(), |text, path| {
            text + " (literal " + &quoted(path) + ")"
        });
        text += &format!("(deny file-write-unlink file-clone{above})\n");
    }
    let sockets: &[PathBuf] = match &rules.net {
        // trustd fetches the addresses a certificate names, and mDNSResponder any name, for
        // whoever asks: with a list neither is reached, and only the run's own sockets are.
        Some(net) => {
            text += &format!(
                "(deny network-outbound)
(allow network-outbound (remote ip \"localhost:{}\"))
(deny network-inbound (local ip \"*:*\"))
(allow network-inbound (local ip \"localhost:*\"))
",
                net.port
            );
            std::slice::from_ref(&net.scratch)
        }
        None => {
            text += "(allow mach-lookup (global-name \"com.apple.trustd\")
 (global-name \"com.apple.trustd.agent\"))
(deny network-outbound (remote unix-socket))
(allow network-outbound (remote unix-socket (path-literal \"/private/var/run/mDNSResponder\")))
";
            &rules.writable
        }
    };
    // One rule a folder: paths listed in one filter matched no socket.
    for path in sockets {
        text += &format!(
            "(allow network-outbound (remote unix-socket (subpath {})))\n",
            quoted(path)
        );
    }
    text
}

/// The folders the code writes that lie above a hidden or locked path.
fn above(rules: &Rules) -> BTreeSet<&Path> {
    rules
        .hidden
        .iter()
        .chain(&rules.locked)
        .flat_map(|path| path.ancestors().skip(1))
        .filter(|dir| rules.writable.iter().any(|root| dir.starts_with(root)))
        .collect()
}

/// The `bwrap` arguments. Each mount covers the ones before it.
fn bwrap_args(rules: &Rules) -> Vec<String> {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let mut args: Vec<String> = [
        "--die-with-parent",
        "--unshare-pid",
        "--unshare-ipc",
        // Run as root, bwrap would leave the command its capabilities, to unmount with.
        "--cap-drop",
        "ALL",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
    ]
    .map(String::from)
    .to_vec();
    // No route out, no loopback of the host's, and none of its abstract sockets.
    if rules.net.is_some() {
        args.push("--unshare-net".into());
    }
    // Sorted, so a closed folder comes before one it holds.
    for dir in rules.closed.iter().filter(|dir| dir.is_dir()) {
        args.extend(["--tmpfs".into(), text(dir)]);
    }
    let mut mount = |flag: &str, paths: &[PathBuf]| {
        let mut paths = paths.to_vec();
        paths.sort();
        paths.dedup();
        for path in paths.iter().filter(|path| path.exists()) {
            args.extend([flag.into(), text(path), text(path)]);
        }
    };
    mount("--ro-bind", &rules.open);
    // A mount point cannot be renamed, so no folder above a masked file moves it out of its
    // mask. Before the locked ones, which a later mount would open again.
    let mut bound = rules.writable.clone();
    bound.extend(above(rules).into_iter().map(Path::to_path_buf));
    mount("--bind", &bound);
    mount("--ro-bind", &rules.locked);
    for path in rules.hidden.iter().filter(|path| !path.is_symlink()) {
        if path.is_dir() {
            args.extend(["--tmpfs".into(), text(path)]);
        } else if path.exists() {
            args.extend(["--ro-bind".into(), "/dev/null".into(), text(path)]);
        }
    }
    args
}

fn tool() -> Result<String, String> {
    if let Some(tool) = std::env::var(TOOL).ok().filter(|tool| !tool.is_empty()) {
        return Ok(tool);
    }
    if cfg!(target_os = "macos") {
        return Ok("/usr/bin/sandbox-exec".into());
    }
    if !cfg!(target_os = "linux") {
        return Err("no sandbox is known for this system".into());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("bwrap"))
        .find(|tool| tool.is_file())
        .map(|tool| tool.display().to_string())
        .ok_or_else(|| "bwrap is not installed (install bubblewrap)".into())
}

/// The git that macOS's shim runs, where developer tools are selected.
fn developer_git() -> Option<PathBuf> {
    let selected = std::env::var_os("DEVELOPER_DIR")
        .map(PathBuf::from)
        .or_else(|| std::fs::read_link("/var/db/xcode_select_link").ok())?;
    Some(selected.join("usr/bin/git")).filter(|git| git.is_file())
}

/// The words that run a command in the sandbox `tool` makes of `rules`.
fn prefix(
    tool: String,
    rules: &Rules,
    scratch: &Path,
    cargo: &Path,
    data: Option<&Path>,
) -> Result<Vec<String>, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let at = |name: &str| scratch.join(name).display().to_string();
    let mut words = vec![exe.display().to_string(), "sandbox-run".into()];
    words.extend([
        format!("HOME={}", at("home")),
        format!("CARGO_HOME={}", cargo.display()),
        format!("TMPDIR={}", at("tmp")),
    ]);
    // HOME moves, and rustup's toolchains do not move with it.
    let rustup = rustup_home().filter(|dir| dir.is_dir());
    words.extend(rustup.map(|dir| format!("RUSTUP_HOME={}", real(dir).display())));
    words.extend(data.map(|dir| format!("XDG_DATA_HOME={}", dir.display())));
    let macos = cfg!(target_os = "macos");
    let path = gate_path();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if macos {
        // /usr/bin/git is a shim that writes a cache outside the sandbox, and says so on stderr
        // where it cannot: the git it leads to comes first. Its neighbours stay shims: the `cc`
        // one finds the SDK.
        let shims = dirs.iter().position(|dir| dir == Path::new("/usr/bin"));
        if let (Some(at), Some(git)) = (shims, developer_git()) {
            let bin = scratch.join("bin");
            std::fs::create_dir(&bin)
                .and_then(|()| std::os::unix::fs::symlink(git, bin.join("git")))
                .map_err(|error| error.to_string())?;
            dirs.insert(at, bin);
        }
    } else {
        // bwrap reopens where a link on PATH leads, not the link: PATH names the folder itself.
        for dir in dirs.iter_mut().filter(|dir| dir.is_absolute()) {
            *dir = real(&dir);
        }
    }
    if let Ok(path) = std::env::join_paths(dirs) {
        words.push(format!("PATH={}", path.to_string_lossy()));
    }
    words.push(format!("VERIFY_SANDBOXED={NAME}"));
    if let Some(net) = &rules.net {
        let proxy = format!("http://verify:{}@127.0.0.1:{}", net.secret, net.port);
        for name in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"] {
            words.push(format!("{name}={proxy}"));
        }
        for name in ["NO_PROXY", "no_proxy"] {
            words.push(format!("{name}=localhost,127.0.0.1,::1"));
        }
    }
    words.extend(["--".into(), tool]);
    if macos {
        words.extend(["-p".into(), profile(rules)]);
    } else {
        words.extend(bwrap_args(rules));
        if let Some(Net {
            proxy: Some(folder),
            exe,
            port,
            ..
        }) = &rules.net
        {
            words.extend([
                format!("{SOCKETS}{}", folder.display()),
                exe.display().to_string(),
                "sandbox-net".into(),
                "relay".into(),
                folder.join("proxy").display().to_string(),
                port.to_string(),
                "--".into(),
            ]);
        }
    }
    Ok(words)
}

/// The paths of the unix sockets `table`, which is /proc/net/unix, names: not the abstract ones,
/// nor one bound by a relative path.
fn bound_paths(table: &str) -> impl Iterator<Item = &str> {
    table.lines().filter_map(|line| {
        // Seven columns, then one space, then the path, spaces and all.
        let mut rest = line;
        for _ in 0..7 {
            rest = rest.trim_start_matches(' ');
            rest = &rest[rest.find(' ')?..];
        }
        rest.strip_prefix(' ').filter(|path| path.starts_with('/'))
    })
}

/// The `bwrap` arguments that put /dev/null over each unix socket of the host, but those in
/// `keep`. Read as each command starts, so it holds those bound by then.
fn socket_masks(keep: &Path) -> std::io::Result<Vec<String>> {
    let table = std::fs::read("/proc/net/unix")?;
    let sockets: BTreeSet<PathBuf> = bound_paths(&String::from_utf8_lossy(&table))
        .filter_map(|path| Path::new(path).canonicalize().ok())
        .filter(|path| !path.starts_with(keep))
        .filter(|path| {
            path.symlink_metadata()
                .is_ok_and(|meta| meta.file_type().is_socket())
        })
        .collect();
    Ok(sockets
        .iter()
        .flat_map(|path| {
            let path = path.to_string_lossy().into_owned();
            ["--ro-bind".into(), "/dev/null".into(), path]
        })
        .collect())
}

/// Run the profile against what it must refuse: reading a file outside, reading it through a hard
/// link, and writing outside. A sandbox that only starts is not one. With `net`, what reaches
/// past the proxy too: see `net`'s probe.
fn canaries(words: &[String], scratch: &Path, net: Option<&Net>) -> Result<(), String> {
    let outside = scratch_dir("chc")?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0");
    let listener = match net {
        Some(net) => Some((net, listener.map_err(|error| error.to_string())?)),
        None => None,
    };
    let probe = match &listener {
        Some((net, listener)) => {
            let at = listener.local_addr().map_err(|error| error.to_string())?;
            vec![net.exe.display().to_string(), at.to_string()]
        }
        None => Vec::new(),
    };
    let (secret, written) = (outside.join("secret"), outside.join("written"));
    let ran = std::fs::write(&secret, "canary\n").map_err(|error| error.to_string());
    let script = r#"cat "$1" >/dev/null 2>&1 && { echo "it read a file outside" >&2; exit 1; }
ln "$1" "$3" 2>/dev/null && cat "$3" >/dev/null 2>&1 && { echo "it read a file outside through a link" >&2; exit 1; }
{ : >"$2"; } 2>/dev/null
[ -z "$5" ] || "$5" sandbox-net probe canary "$6" || exit 1
: >"$4" && echo ran"#;
    let done = ran.and_then(|()| {
        Command::new(&words[0])
            .args(&words[1..])
            .args(["bash", "-c", script, "_"])
            .args([&secret, &written])
            .args([scratch.join("tmp/link"), scratch.join("tmp/own")])
            .args(&probe)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| error.to_string())
    });
    let wrote = written.exists();
    let _ = std::fs::remove_dir_all(&outside);
    let out = done?;
    if wrote {
        return Err("it wrote a file outside".into());
    }
    if out.status.success() && out.stdout == b"ran\n" {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said = said.trim();
    Err(match said.is_empty() {
        true => format!("the canary command failed ({})", out.status),
        false => said.into(),
    })
}

/// Whether this process already runs where `~/.ssh` cannot be listed and the home folder cannot be
/// written, as a worker's sandbox leaves it.
fn outer_sandbox() -> bool {
    let denied = |error: std::io::Error| error.kind() == std::io::ErrorKind::PermissionDenied;
    let Some(home) = home() else { return false };
    let listed = std::fs::read_dir(home.join(".ssh"));
    let closed = listed.map_or_else(
        |error| error.kind() == std::io::ErrorKind::NotFound || denied(error),
        |_| false,
    );
    let probe = home.join(format!(".claude-hooks-canary-{}", std::process::id()));
    let written = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(&probe);
    let _ = std::fs::remove_file(&probe);
    closed && written.is_err_and(denied)
}

/// Name the repository to every git call this run makes after the branch's code, so that
/// nothing that code leaves in the tree chooses it.
fn pin_git(checkout: &Path) -> Result<(), String> {
    let dir = git(checkout, &["rev-parse", "--absolute-git-dir"])
        .ok_or("git cannot name this tree's git directory")?;
    std::env::set_var("GIT_DIR", dir);
    std::env::set_var("GIT_WORK_TREE", checkout);
    Ok(())
}

/// The host list, and where it came from. Where the profile is the tree's own, the environment's
/// comes first, else the file's: an open network would be the looser of the two.
fn domains(config: &Config, own: bool) -> (String, &'static str) {
    let environment = std::env::var(net::KEY).unwrap_or_default();
    let file = config.own(net::KEY);
    let from_file = match own {
        true => environment.trim().is_empty(),
        false => file.is_some(),
    };
    match from_file {
        true => (file.unwrap_or_default().to_string(), "project.env"),
        false => (environment, "the environment"),
    }
}

/// The values of `KEY`, `VERIFY_ALLOWED_READS` and `DEPS_DIRS`, in that order. Only the caller's
/// environment says `KEY`; where the profile is the tree's own, the branch wrote it, so only the
/// environment says the others too.
fn keys(config: &Config, own: bool) -> [String; 3] {
    [KEY, "VERIFY_ALLOWED_READS", "DEPS_DIRS"].map(|key| {
        if !own && key != KEY {
            return config.get(key);
        }
        let value = std::env::var(key).unwrap_or_default();
        if config
            .own(key)
            .is_some_and(|set| !set.is_empty() && set != value)
        {
            // The install still reads DEPS_DIRS.
            let left = match key {
                "DEPS_DIRS" => "unhides no file",
                _ => "is not read",
            };
            eprintln!("verify: {key} of project.env {left}: set it in the environment.");
        }
        value
    })
}

/// A hidden file the code could move or lead elsewhere: its path, where that resolves, and its
/// inode where one is kept.
#[derive(Debug)]
struct Pin {
    path: PathBuf,
    leads: Option<PathBuf>,
    inode: Option<u64>,
    /// The admin dir of the worktree it is, where no step can remove that.
    admin: Option<PathBuf>,
}

static PINS: OnceLock<Vec<Pin>> = OnceLock::new();

fn pins(rules: &Rules, inodes: bool) -> Vec<Pin> {
    rules
        .hidden
        .iter()
        .filter(|path| rules.writable.iter().any(|root| path.starts_with(root)))
        .filter_map(|path| {
            let inode = path.symlink_metadata().ok()?.ino();
            Some(Pin {
                path: path.clone(),
                leads: path.canonicalize().ok(),
                inode: inodes.then_some(inode),
                admin: kept_admin(path, rules),
            })
        })
        .collect()
}

/// The admin dir of the worktree at `path`, where no step can remove it.
fn kept_admin(path: &Path, rules: &Rules) -> Option<PathBuf> {
    admin_of(path).filter(|admin| rules.locked.iter().any(|kept| admin.starts_with(kept)))
}

/// A worktree gone with its admin dir was removed, not moved: no step can remove that dir.
fn removed(path: &Path, admin: &Path) -> bool {
    !path.exists() && !admin.exists()
}

/// The worktrees `rules` mounts over, each with its admin dir.
fn mounted_trees(rules: &Rules) -> Vec<(PathBuf, PathBuf)> {
    let paths = rules.closed.iter().chain(&rules.hidden);
    paths
        .filter_map(|path| Some((path.clone(), kept_admin(path, rules)?)))
        .collect()
}

static TREES: OnceLock<Vec<(PathBuf, PathBuf)>> = OnceLock::new();

/// `words` without the `bwrap` mounts on a tree of `trees` that git has removed since they were
/// built: such a mount would make the folder again, or fail.
fn unmounted(mut words: Vec<String>, trees: &[(PathBuf, PathBuf)]) -> Vec<String> {
    let gone: Vec<&Path> = trees
        .iter()
        .filter(|(tree, admin)| removed(tree, admin))
        .map(|(tree, _)| tree.as_path())
        .collect();
    let mut at = 0;
    while at < words.len() {
        // A mount's destination is its last word.
        let len = match words[at].as_str() {
            "--tmpfs" => 2,
            "--bind" | "--ro-bind" => 3,
            _ => 1,
        };
        let on_gone = len > 1
            && words
                .get(at + len - 1)
                .is_some_and(|to| gone.iter().any(|tree| Path::new(to).starts_with(tree)));
        if on_gone {
            words.drain(at..at + len);
        } else {
            at += 1;
        }
    }
    words
}

/// The pins of this system: only `bwrap` mounts over an inode, which a saved file changes.
fn run_pins(rules: &Rules) -> Vec<Pin> {
    pins(rules, cfg!(target_os = "linux"))
}

/// The first of `pins` that is no longer the file it was, or no longer leads where it did: a mask
/// by its path would miss it.
fn moved(pins: &[Pin]) -> Option<&Path> {
    let gone = |pin: &&Pin| {
        let admin = pin.admin.as_ref();
        admin.is_some_and(|admin| removed(&pin.path, admin))
    };
    pins.iter()
        .filter(|pin| !gone(pin))
        .find(|pin| {
            let same = pin.path.symlink_metadata().is_ok_and(|meta| {
                pin.inode.is_none_or(|inode| meta.ino() == inode)
                    // A link that led nowhere had no secret to move away from.
                    && (pin.leads.is_none() || pin.path.canonicalize().ok() == pin.leads)
            });
            !same
        })
        .map(|pin| pin.path.as_path())
}

/// Make the sandbox for the branch's code in `checkout`, which `command` and `wrap` then apply.
/// `git_dirs` stay readable, and never writable. `main` is the main checkout, where git names one.
/// `live` says the checkout is one someone works in, which may hold secrets. Err says why this
/// system cannot contain the code.
pub fn enter(
    config: &Config,
    checkout: &Path,
    git_dirs: &[PathBuf],
    main: Option<&Path>,
    live: bool,
) -> Result<(), String> {
    let set = |name: &'static str, prefix: Vec<String>, folders: Vec<PathBuf>| {
        let _ = ACTIVE.set(Active {
            name,
            prefix,
            folders,
        });
        Ok(())
    };
    let own = main.is_none_or(|main| real(main) == real(checkout));
    let [switch, reads, deps] = keys(config, own);
    let (list, source) = domains(config, own);
    // What a run with no sandbox of its own owes a project that lists hosts.
    let unenforced = || {
        if !list.trim().is_empty() {
            eprintln!("network: {} is not enforced by this run.", net::KEY);
        }
    };
    match switch.as_str() {
        "off" => {
            unenforced();
            return set("off", unsandboxed(), Vec::new());
        }
        "" => {}
        other => {
            return Err(format!(
                "{KEY} is \"{other}\": leave it empty, or set \"off\""
            ))
        }
    }
    let mut entries = net::parse(&list)?;
    let hosts = entries.len();
    let tool = tool()?;
    sweep(Path::new("/tmp"));
    let scratch = scratch_dir("chv")?;
    let mut proxy_folder = None;
    let mut build = || -> Result<Vec<String>, String> {
        for name in ["home", "tmp"] {
            std::fs::create_dir(scratch.join(name)).map_err(|error| error.to_string())?;
        }
        let target = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
        let cargo = cargo_home(checkout, main, target.as_deref(), &scratch)?;
        // A tree `verify` checked out goes with the run, and needs nothing kept.
        let data = live.then(|| data_home(checkout, &scratch)).transpose()?;
        let folders: Vec<&Path> = [&scratch, &cargo]
            .into_iter()
            .chain(&data)
            .map(PathBuf::as_path)
            .collect();
        let listed = hosts > 0;
        let mut rules = rules(
            checkout, git_dirs, main, live, &folders, &reads, &deps, listed,
        )?;
        // A proxy that cannot listen is told after the canaries, so that a sandbox which does not
        // start inside another says that first.
        let started = match hosts {
            0 => Ok(()),
            _ => start_proxy(std::mem::take(&mut entries), &scratch, &mut proxy_folder)
                .map(|net| restrict(&mut rules, net)),
        };
        let words = prefix(tool.clone(), &rules, &scratch, &cargo, data.as_deref())?;
        canaries(&words, &scratch, rules.net.as_ref())?;
        started.map_err(|error| format!("{} has no proxy: {error}", net::KEY))?;
        // macOS denies the move of a hidden file, so there an editor's save, which changes the
        // inode, turns no run red. Neither system stops a link on the way from being repointed.
        let _ = PINS.set(run_pins(&rules));
        let _ = TREES.set(mounted_trees(&rules));
        Ok(words)
    };
    let built = build();
    let folders: Vec<PathBuf> = [Some(scratch), proxy_folder]
        .into_iter()
        .flatten()
        .collect();
    match built {
        Ok(words) => {
            pin_git(checkout)?;
            if hosts > 0 {
                eprintln!("network: only the hosts of {}, from {source}.", net::KEY);
            }
            set(NAME, words, folders)
        }
        Err(reason) => {
            for folder in &folders {
                let _ = std::fs::remove_dir_all(folder);
            }
            // A worker's bare verify: a sandbox does not start inside its own on macOS.
            let worker = std::env::var_os("AGENT_WORKER").is_some_and(|worker| !worker.is_empty());
            if worker && reason.contains("sandbox_apply") && outer_sandbox() {
                eprintln!("verify: no sandbox of its own ({reason}): the worker's one holds.");
                unenforced();
                return set("worker sandbox, not verify's", unsandboxed(), Vec::new());
            }
            Err(reason)
        }
    }
}

/// Start the proxy of `entries`: on this machine's loopback for seatbelt, on a unix socket in a
/// folder of its own, named in `folder`, for bwrap.
fn start_proxy(
    entries: Vec<net::Entry>,
    scratch: &Path,
    folder: &mut Option<PathBuf>,
) -> Result<Net, String> {
    let exe = real(std::env::current_exe().map_err(|error| error.to_string())?);
    let secret = net::secret().map_err(|error| error.to_string())?;
    let (port, proxy) = if cfg!(target_os = "macos") {
        let port = net::proxy_on_loopback(entries, &secret).map_err(|error| error.to_string())?;
        (port, None)
    } else {
        // Outside what the code writes: a socket it moved would take the relay elsewhere.
        let own = folder.insert(scratch_dir("chv-net")?).clone();
        net::proxy_at(entries, &secret, &own.join("proxy")).map_err(|error| error.to_string())?;
        (RELAY_PORT, Some(own))
    };
    Ok(Net {
        port,
        exe,
        proxy,
        scratch: scratch.to_path_buf(),
        secret,
    })
}

/// Stop red where a step moved or replaced a hidden file, as deleting a linked one does.
pub fn check_moved() {
    if let Some(path) = PINS.get().and_then(|pins| moved(pins)) {
        eprintln!(
            "verify: red: a step moved or replaced {}, which the sandbox hides: restore it before the next verify",
            path.display()
        );
        leave();
        exit(1);
    }
}

/// The words that run `program` in this run's sandbox: `program` alone outside one.
pub fn wrap(program: &str) -> Vec<String> {
    check_moved();
    let words = ACTIVE
        .get()
        .map_or_else(Vec::new, |active| active.prefix.clone());
    let mut words = unmounted(words, TREES.get().map_or(&[], Vec::as_slice));
    words.push(program.into());
    words
}

pub fn command(program: &str) -> Command {
    let words = wrap(program);
    let mut command = Command::new(&words[0]);
    command.args(&words[1..]);
    command
}

/// What ran the branch's code, for the verdict line.
pub fn name() -> &'static str {
    ACTIVE.get().map_or("off", |active| active.name)
}

/// Delete the run's scratch folder. Every way out of `verify` passes here.
pub fn leave() {
    for folder in ACTIVE.get().map_or(&[][..], |active| &active.folders) {
        if let Err(error) = remove(folder) {
            println!("left behind: {}: {error}", folder.display());
        }
    }
}

static GROUP: AtomicI32 = AtomicI32::new(0);
/// A signal that came while `GROUP` named no group yet.
static PENDING: AtomicI32 = AtomicI32::new(0);

extern "C" fn forward(signal: libc::c_int) {
    let group = GROUP.load(Ordering::SeqCst);
    if group > 0 {
        unsafe { libc::kill(-group, signal) };
    } else {
        PENDING.store(signal, Ordering::SeqCst);
    }
}

/// Name the command's group to `forward`, and hand it what arrived before there was one.
fn started(group: i32) {
    GROUP.store(group, Ordering::SeqCst);
    let signal = PENDING.swap(0, Ordering::SeqCst);
    if signal != 0 && group > 0 {
        unsafe { libc::kill(-group, signal) };
    }
}

/// `sandbox-run [KEY=VALUE]... -- <command> [<arg>]...`: run the command in a session of its own,
/// with no terminal, only `KEPT_ENV` and the keys named, and no descriptor past stderr. What it
/// leaves running in its process group is killed when it ends.
pub fn run(args: &[String]) {
    let Some(split) = args.iter().position(|arg| arg == "--") else {
        eprintln!("sandbox-run: usage: sandbox-run [KEY=VALUE]... -- <command> [<arg>]...");
        exit(2)
    };
    let set = &args[..split];
    let mut words = args[split + 1..].to_vec();
    if let Some((at, keep)) = words
        .iter()
        .enumerate()
        .find_map(|(at, word)| Some((at, PathBuf::from(word.strip_prefix(SOCKETS)?))))
    {
        let masks = socket_masks(&keep).unwrap_or_else(|error| {
            eprintln!("sandbox-run: cannot list the unix sockets to hide: {error}");
            exit(1)
        });
        words.splice(at..=at, masks);
    }
    let Some((program, rest)) = words.split_first() else {
        eprintln!("sandbox-run: no command");
        exit(2)
    };
    let mut command = Command::new(program);
    command.args(rest).env_clear().stdin(Stdio::null());
    for name in KEPT_ENV {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.envs(set.iter().filter_map(|pair| pair.split_once('=')));
    // Only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            let most = libc::sysconf(libc::_SC_OPEN_MAX).clamp(256, 4096) as libc::c_int;
            for descriptor in 3..most {
                libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(())
        });
    }
    let handler = forward as extern "C" fn(libc::c_int) as libc::sighandler_t;
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe {
            if libc::signal(signal, handler) == libc::SIG_IGN {
                libc::signal(signal, libc::SIG_IGN);
            }
        }
    }
    let mut child = command.spawn().unwrap_or_else(|error| {
        eprintln!("sandbox-run: {program}: {error}");
        exit(127)
    });
    let group = i32::try_from(child.id()).unwrap_or(0);
    started(group);
    let status = child.wait();
    GROUP.store(0, Ordering::SeqCst);
    if group > 0 {
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    let Ok(status) = status else { exit(1) };
    // An interrupt that killed the command ends this run the same way, as gate-lock expects.
    if status.signal() == Some(libc::SIGINT) {
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::raise(libc::SIGINT);
        }
    }
    exit(
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
    )
}

#[cfg(test)]
#[path = "sandbox_test.rs"]
mod tests;
