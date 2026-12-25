//! Where `verify` runs the branch's own code: `sandbox-exec` on macOS, `bwrap` on Linux. That
//! code reads no home folder, temp folder or state directory but what `enter` reopens, and writes
//! only the checkout, its build directory and a scratch folder of the run. The network is open.
// setsid, the descriptor flags and signal forwarding have no safe std form.
#![allow(unsafe_code)]
use crate::common::{agent_work, anchor_here, git, Config};
use crate::worker_launch::denied_reads;
use crate::worker_merge::fresh_dir;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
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
    scratch: Option<PathBuf>,
    /// In the Linux sandbox, its writable folders: each command masks the sockets outside them.
    writable: Option<Vec<PathBuf>>,
}

static ACTIVE: OnceLock<Active> = OnceLock::new();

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
    let written: Vec<PathBuf> = main
        .into_iter()
        .chain(target.map(PathBuf::from).filter(|dir| dir.is_absolute()))
        .flat_map(|dir| [real(&dir), dir])
        .collect();
    let inside = |entry: &Path| written.iter().any(|dir| entry.starts_with(dir));
    let trusted = std::env::split_paths(&path)
        .filter(|entry| entry.is_absolute() && !inside(entry) && !inside(&real(entry)));
    if let Ok(trusted) = std::env::join_paths(trusted) {
        std::env::set_var("PATH", trusted);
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

/// The toolchain folders of `PATH` that lie in a closed folder. A `bin` brings its `lib`,
/// `libexec` and `include`, never its parent, which may hold credentials.
fn toolchain(closed: &[PathBuf]) -> Vec<PathBuf> {
    let path = gate_path();
    let mut open = Vec::new();
    for entry in std::env::split_paths(&path).filter(|entry| entry.is_absolute()) {
        let entry = real(entry);
        // A folder that holds a closed one would reopen it whole.
        if !closed.iter().any(|root| entry.starts_with(root))
            || closed.iter().any(|root| root.starts_with(&entry))
        {
            continue;
        }
        if entry.ends_with("bin") {
            if let Some(parent) = entry.parent() {
                open.extend(["lib", "libexec", "include"].map(|name| parent.join(name)));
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

/// The ignored secrets of a live checkout, and the other worktrees under a main checkout. A tree
/// `verify` checked out itself holds none.
fn live_secrets(checkout: &Path, deps: &str) -> Result<Vec<PathBuf>, String> {
    let ignored = [
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
    ];
    let listed = git(checkout, &ignored).ok_or("git cannot list this tree's ignored files")?;
    let mut hidden: Vec<PathBuf> = listed
        .split('\0')
        // Packages and build outputs name files `credentials*` that hold no secret.
        .filter(|path| {
            !path
                .split('/')
                .any(|part| ["node_modules", "target", "site-packages"].contains(&part))
                && !deps
                    .split_whitespace()
                    .any(|dir| Path::new(path).starts_with(dir))
        })
        .filter(|path| path.split('/').any(secret_name))
        .map(|path| checkout.join(path))
        .collect();
    hidden.push(checkout.join(".worktrees"));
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
fn cargo_home(checkout: &Path, scratch: &Path) -> Result<PathBuf, String> {
    let target = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
    let kept = target
        .as_deref()
        .and_then(Path::parent)
        // Inside the checkout it would leave the tree dirty.
        .filter(|dir| dir.is_absolute() && !dir.starts_with(checkout))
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

/// The folders of the system that no run reads.
fn system_folders(linux: bool) -> &'static [&'static str] {
    if !linux {
        return &[
            "/Users",
            "/private/tmp",
            "/private/var/tmp",
            "/private/var/folders",
            "/Volumes",
        ];
    }
    // The last four hold the socket of a daemon that acts as root: closed whole, one that starts
    // or restarts during a command stays out of reach, as a mask on its file would not.
    &[
        "/home",
        "/root",
        "/tmp",
        "/var/tmp",
        "/run",
        "/media",
        "/mnt",
        "/var/lib/lxd",
        "/var/lib/incus",
        "/var/snap/lxd",
        "/nix/var/nix/daemon-socket",
    ]
}

/// The sockets that name services answer on, which the branch's code may reach.
const NAME_SERVICES: [&str; 2] = ["/run/systemd/resolve", "/var/lib/sss/pipes"];

/// The socket files that `table`, the text of `/proc/net/unix`, names outside `writable`. A
/// connection crosses a read-only mount, so each one needs a mask of its own.
fn host_sockets(table: &[u8], writable: &[PathBuf]) -> Vec<PathBuf> {
    let table = String::from_utf8_lossy(table);
    let paths: BTreeSet<PathBuf> = table
        .lines()
        .filter_map(|line| {
            // Seven columns come before the path, which may hold spaces.
            let rest = (0..7).fold(line, |rest, _| {
                let rest = rest.trim_start();
                &rest[rest.find(' ').unwrap_or(rest.len())..]
            });
            // An abstract name starts with `@`, and a relative path names no file from here.
            rest.strip_prefix(' ').filter(|path| path.starts_with('/'))
        })
        .map(real)
        .filter(|path| {
            path.metadata()
                .is_ok_and(|meta| meta.file_type().is_socket())
                && !writable.iter().any(|root| path.starts_with(root))
                && !NAME_SERVICES.iter().any(|root| path.starts_with(root))
        })
        .collect();
    paths.into_iter().collect()
}

/// The host's sockets as they are now, on Linux.
fn listed_sockets(writable: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    if !cfg!(target_os = "linux") {
        return Ok(Vec::new());
    }
    let table = std::fs::read("/proc/net/unix")
        .map_err(|error| format!("cannot read /proc/net/unix: {error}"))?;
    Ok(host_sockets(&table, writable))
}

/// The `bwrap` arguments that put `/dev/null` over each of `sockets`.
fn masks(sockets: &[PathBuf]) -> Vec<String> {
    sockets
        .iter()
        .flat_map(|path| {
            ["--ro-bind", "/dev/null", &path.to_string_lossy()].map(String::from)
        })
        .collect()
}

fn rules(
    config: &Config,
    checkout: &Path,
    git_dirs: &[PathBuf],
    live: bool,
    own: &[&Path],
) -> Result<Rules, String> {
    let system = system_folders(cfg!(target_os = "linux"));
    let checkout = real(checkout);
    let state = checkout.to_str().and_then(agent_work).map(real);
    let mut closed: Vec<PathBuf> = system.iter().map(real).chain(home()).chain(state).collect();
    closed.sort();
    closed.dedup();
    let mut open = toolchain(&closed);
    if cfg!(target_os = "linux") {
        open.extend(resolvers(Path::new("/etc/resolv.conf")));
    }
    open.extend(rustup_home().map(real));
    open.extend(git_dirs.iter().map(real));
    // `config` is the caller's: a branch cannot name what of the home folder it reads.
    let extra = config.get("VERIFY_ALLOWED_READS");
    open.extend(extra.split_whitespace().map(expand));
    let mut writable = vec![checkout.clone()];
    writable.extend(own.iter().map(|dir| dir.to_path_buf()));
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR").filter(|dir| !dir.is_empty()) {
        writable.push(own_dir(&checkout.join(target), &checkout)?);
    }
    let mut locked = vec![checkout.join(".git")];
    locked.extend(git_dirs.iter().map(real));
    // The globs among them name files of a checkout, which `live_secrets` finds.
    let mut hidden: Vec<PathBuf> = denied_reads()?
        .iter()
        .filter(|path| !path.contains('*'))
        .map(|path| expand(path))
        .collect();
    if live {
        locked.push(checkout.join(".claude"));
        hidden.extend(live_secrets(&checkout, &config.get("DEPS_DIRS"))?);
    }
    Ok(Rules {
        closed,
        open,
        writable,
        locked,
        hidden,
    })
}

fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), home()) {
        (Some(rest), Some(home)) => real(home.join(rest)),
        _ => real(path),
    }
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
 (global-name \"com.apple.SystemConfiguration.DNSConfiguration\")
 (global-name \"com.apple.trustd\")
 (global-name \"com.apple.trustd.agent\"))
(deny signal)
(allow signal (target same-sandbox))
(deny process-info*)
(allow process-info* (target same-sandbox))
(deny sysctl-read (sysctl-name-prefix \"kern.procargs\"))
(deny file-write*)
(allow file-write* (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/ptmx\")
 (literal \"/dev/dtracehelper\") (regex #\"^/dev/ttys[0-9]+$\"))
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
    let above: BTreeSet<&Path> = rules
        .hidden
        .iter()
        .chain(&rules.locked)
        .flat_map(|path| path.ancestors().skip(1))
        .filter(|dir| rules.writable.iter().any(|root| dir.starts_with(root)))
        .collect();
    if !above.is_empty() {
        let above = above.iter().fold(String::new(), |text, path| {
            text + " (literal " + &quoted(path) + ")"
        });
        text += &format!("(deny file-write-unlink file-clone{above})\n");
    }
    text += "(deny network-outbound (remote unix-socket))
(allow network-outbound (remote unix-socket (path-literal \"/private/var/run/mDNSResponder\")))
";
    // One rule a folder: paths listed in one filter matched no socket.
    for path in &rules.writable {
        text += &format!(
            "(allow network-outbound (remote unix-socket (subpath {})))\n",
            quoted(path)
        );
    }
    text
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
    // Sorted, so a closed folder comes before one it holds.
    for dir in rules.closed.iter().filter(|dir| dir.is_dir()) {
        args.extend(["--tmpfs".into(), text(dir)]);
    }
    let mut mount = |flag: &str, paths: &[PathBuf]| {
        let mut paths = paths.to_vec();
        paths.sort();
        for path in paths.iter().filter(|path| path.exists()) {
            args.extend([flag.into(), text(path), text(path)]);
        }
    };
    mount("--ro-bind", &rules.open);
    mount("--bind", &rules.writable);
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
    words.extend(["--".into(), tool]);
    if macos {
        words.extend(["-p".into(), profile(rules)]);
    } else {
        words.extend(bwrap_args(rules));
    }
    Ok(words)
}

/// Run the profile against what it must refuse: reading a file outside, reading it through a hard
/// link, writing outside and, last, finding one of the host's `sockets`. A sandbox that only
/// starts is not one.
fn canaries(words: &[String], scratch: &Path, sockets: &[PathBuf]) -> Result<(), String> {
    let outside = scratch_dir("chc")?;
    let (secret, written) = (outside.join("secret"), outside.join("written"));
    let ran = std::fs::write(&secret, "canary\n").map_err(|error| error.to_string());
    let script = r#"cat "$1" >/dev/null 2>&1 && { echo "it read a file outside" >&2; exit 1; }
ln "$1" "$3" 2>/dev/null && cat "$3" >/dev/null 2>&1 && { echo "it read a file outside through a link" >&2; exit 1; }
{ : >"$2"; } 2>/dev/null
: >"$4" || exit 1
shift 4
for socket; do
    [ -S "$socket" ] && { echo "it reaches the socket $socket" >&2; exit 1; }
done
echo ran"#;
    let done = ran.and_then(|()| {
        Command::new(&words[0])
            .args(&words[1..])
            .args(["bash", "-c", script, "_"])
            .args([&secret, &written])
            .args([scratch.join("tmp/link"), scratch.join("tmp/own")])
            .args(sockets)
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

/// Make the sandbox for the branch's code in `checkout`, which `command` and `wrap` then apply.
/// `git_dirs` stay readable, and never writable. `live` says the checkout is one someone works in,
/// which may hold secrets. Err says why this system cannot contain the code.
pub fn enter(
    config: &Config,
    checkout: &Path,
    git_dirs: &[PathBuf],
    live: bool,
) -> Result<(), String> {
    let set = |name: &'static str, prefix: Vec<String>, scratch: Option<PathBuf>, writable| {
        let _ = ACTIVE.set(Active {
            name,
            prefix,
            scratch,
            writable,
        });
        Ok(())
    };
    match config.get(KEY).as_str() {
        "off" => return set("off", unsandboxed(), None, None),
        "" => {}
        other => {
            return Err(format!(
                "{KEY} is \"{other}\": leave it empty, or set \"off\""
            ))
        }
    }
    let tool = tool()?;
    sweep(Path::new("/tmp"));
    let scratch = scratch_dir("chv")?;
    let build = || -> Result<(Vec<String>, Vec<PathBuf>), String> {
        for name in ["home", "tmp"] {
            std::fs::create_dir(scratch.join(name)).map_err(|error| error.to_string())?;
        }
        let cargo = cargo_home(checkout, &scratch)?;
        // A tree `verify` checked out goes with the run, and needs nothing kept.
        let data = live.then(|| data_home(checkout, &scratch)).transpose()?;
        let own: Vec<&Path> = [&scratch, &cargo]
            .into_iter()
            .chain(&data)
            .map(PathBuf::as_path)
            .collect();
        let rules = rules(config, checkout, git_dirs, live, &own)?;
        let words = prefix(tool, &rules, &scratch, &cargo, data.as_deref())?;
        let sockets = listed_sockets(&rules.writable)?;
        let now = [words.clone(), masks(&sockets)].concat();
        canaries(&now, &scratch, &sockets)?;
        Ok((words, rules.writable))
    };
    match build() {
        Ok((words, writable)) => {
            pin_git(checkout)?;
            let writable = cfg!(target_os = "linux").then_some(writable);
            set(NAME, words, Some(scratch), writable)
        }
        Err(reason) => {
            let _ = std::fs::remove_dir_all(&scratch);
            // A worker's bare verify: a sandbox does not start inside its own on macOS.
            let worker = std::env::var_os("AGENT_WORKER").is_some_and(|worker| !worker.is_empty());
            if worker && reason.contains("sandbox_apply") && outer_sandbox() {
                eprintln!("verify: no sandbox of its own ({reason}): the worker's one holds.");
                return set("worker sandbox, not verify's", unsandboxed(), None, None);
            }
            Err(reason)
        }
    }
}

/// The words that run `program` in this run's sandbox: `program` alone outside one.
pub fn wrap(program: &str) -> Vec<String> {
    let active = ACTIVE.get();
    let mut words = active.map_or_else(Vec::new, |active| active.prefix.clone());
    // Listed for each command: a socket made or removed since the last one is taken as it is.
    if let Some(writable) = active.and_then(|active| active.writable.as_ref()) {
        let sockets = listed_sockets(writable).unwrap_or_else(|reason| {
            eprintln!("verify: red: {reason}");
            std::process::exit(1)
        });
        words.extend(masks(&sockets));
    }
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
    if let Some(scratch) = ACTIVE.get().and_then(|active| active.scratch.as_ref()) {
        if let Err(error) = remove(scratch) {
            println!("left behind: {}: {error}", scratch.display());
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
    let (set, words) = (&args[..split], &args[split + 1..]);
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
