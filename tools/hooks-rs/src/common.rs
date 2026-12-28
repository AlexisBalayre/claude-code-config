use regex_lite::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Make the directory `dir` if it is missing, and fail when it is a link or not a directory:
/// a link a worker planted there would send the lead's files where it chose. An empty file is
/// what the sandbox of a worker leaves at a denied path that was missing, so it makes way.
pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    let bad = |what: &str| std::io::Error::other(format!("{}: {what}", dir.display()));
    // Two lead commands can make the folder at once: the loser finds a real one.
    let make = || match std::fs::create_dir(dir) {
        Err(error)
            if error.kind() == std::io::ErrorKind::AlreadyExists
                && std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) =>
        {
            Ok(())
        }
        made => made,
    };
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(meta) if meta.is_file() && meta.len() == 0 => match std::fs::remove_file(dir) {
            // A winner may have made the folder first: unlinking a folder fails, not NotFound.
            Err(error)
                if error.kind() != std::io::ErrorKind::NotFound
                    && !std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) =>
            {
                Err(error)
            }
            _ => make(),
        },
        Ok(_) => Err(bad("a link or not a directory")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => make(),
        Err(error) => Err(error),
    }
}

/// Open the file `path` empty for writing. It fails on a link, which it does not follow, and on
/// a file with another hard link, which no flag tells from the file it stands in for.
pub fn open_nofollow(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    // Without O_TRUNC: the file is checked before anything of it is lost.
    let file = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    if file.metadata()?.nlink() > 1 {
        return Err(std::io::Error::other(format!(
            "{}: has another hard link",
            path.display()
        )));
    }
    file.set_len(0)?;
    Ok(file)
}

/// Write `text` to the file `path`, as `open_nofollow` opens it.
pub fn write_nofollow(path: &Path, text: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    open_nofollow(path)?.write_all(text)
}

/// The text of `path`, or None when it is missing or a link.
pub fn read_nofollow(path: &Path) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut text = String::new();
    std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// Append whole lines to `lead-inbox.txt` in `work`, after a newline when the file ends in a
/// fragment an interrupted append left.
pub fn append_inbox(work: &Path, lines: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::FileExt;
    std::fs::create_dir_all(work)?;
    let mut file = std::fs::File::options()
        .read(true)
        .append(true)
        .create(true)
        .open(work.join("lead-inbox.txt"))?;
    let length = file.metadata()?.len();
    let mut last = [b'\n'];
    if length > 0 {
        file.read_exact_at(&mut last, length - 1)?;
    }
    let start = if last[0] == b'\n' { "" } else { "\n" };
    file.write_all(format!("{start}{lines}").as_bytes())
}

pub fn block(message: &str) -> ! {
    eprintln!("BLOCKED: {message}");
    exit(2)
}

pub fn stdin() -> Option<String> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).ok()?;
    Some(input)
}

pub fn payload() -> Option<Value> {
    serde_json::from_str(&stdin()?).ok()
}

/// Match as `grep -E` does: line by line, so `$` and `[[:space:]]` never cross a newline.
pub fn grep(text: &str, pattern: &str) -> bool {
    let re = Regex::new(pattern).unwrap_or_else(|_| exit(2));
    text.lines().any(|line| re.is_match(line))
}

pub fn project_dir() -> String {
    std::env::var("CLAUDE_PROJECT_DIR")
        .ok()
        .filter(|dir| !dir.is_empty())
        .unwrap_or_else(|| ".".into())
}

pub type GitEnv = Vec<(String, String)>;

static PIN: OnceLock<GitEnv> = OnceLock::new();

/// A git call under this run's pin. Only git gets it: a lint or test command must find the
/// repositories it builds itself.
pub fn git_command() -> Command {
    let mut command = Command::new("git");
    command.envs(pinned());
    command
}

/// This run's pin, for a program that runs git itself.
pub fn pinned() -> GitEnv {
    PIN.get().cloned().unwrap_or_default()
}

pub fn pin(env: GitEnv) {
    let _ = PIN.set(env);
}

/// Config that outranks every file: a relative hook or monitor path in the real config would
/// resolve inside a worker's tree. It goes after the entries the user's shell exports, since
/// later ones win. Before git 2.36 a core.fsmonitor of "false" names a hook command; an empty
/// one is off on all.
pub fn neutral_config() -> GitEnv {
    let inherited: usize = std::env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(0);
    let mut env = Vec::new();
    for (i, (key, value)) in [("core.hooksPath", "/dev/null"), ("core.fsmonitor", "")]
        .into_iter()
        .enumerate()
    {
        env.push((format!("GIT_CONFIG_KEY_{}", inherited + i), key.into()));
        env.push((format!("GIT_CONFIG_VALUE_{}", inherited + i), value.into()));
    }
    env.push(("GIT_CONFIG_COUNT".into(), (inherited + 2).to_string()));
    env
}

/// Whether the repository `common` reads no per-worktree config, which a worker writes and no
/// variable turns off. Read by path, since that config could say "false" itself. Only a clean
/// "false" or an unset key (exit 1) counts.
fn worktree_config_off(common: &str) -> bool {
    Command::new("git")
        .env("GIT_DIR", common)
        .env("GIT_COMMON_DIR", common)
        .args(["config", "--file", &format!("{common}/config")])
        .args(["--bool", "extensions.worktreeConfig"])
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|out| {
            out.status.code() == Some(1) || (out.status.success() && out.stdout == b"false\n")
        })
}

/// Err unless `worktree_config_off`, for a lead call that reads the config of `common`.
pub fn refuse_worktree_config(common: &Path) -> Result<(), String> {
    if worktree_config_off(&common.display().to_string()) {
        return Ok(());
    }
    Err(format!(
        "extensions.worktreeConfig is on or unreadable in {}, so git would read config a worker writes",
        common.display()
    ))
}

pub fn same_place(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// The one admin dir under `common` whose `gitdir` names the worktree `tree`. None when two do,
/// since one of them was planted.
pub fn admin_dir(common: &Path, tree: &Path) -> Option<PathBuf> {
    let mut named = std::fs::read_dir(common.join("worktrees"))
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .filter(|dir| {
            std::fs::read_to_string(dir.join("gitdir")).is_ok_and(|text| {
                let link = dir.join(text.trim_end());
                // The parent alone is resolved: the worker may have made `.git` itself a link.
                link.file_name().is_some_and(|name| name == ".git")
                    && link.parent().is_some_and(|parent| same_place(parent, tree))
            })
        });
    match (named.next(), named.next()) {
        (found, None) => found,
        _ => None,
    }
}

/// The main checkout above `dir`, with the entry of its `.worktrees/` that holds `dir` when one
/// does. Found by path alone. None where `dir` is in neither, as in a worktree kept elsewhere.
pub fn anchor(dir: &Path) -> Result<Option<(PathBuf, Option<PathBuf>)>, String> {
    let dirs: Vec<&Path> = dir.ancestors().collect();
    // Outermost first: a worker can nest another `.worktrees/` inside its own worktree.
    for window in dirs.windows(3).rev() {
        let (tree, holder, main) = (window[0], window[1], window[2]);
        if holder.file_name().is_none_or(|name| name != ".worktrees") {
            continue;
        }
        if let Ok(dotgit) = main.join(".git").symlink_metadata() {
            if !dotgit.is_dir() {
                return Err(format!(
                    "{}/.git is not a directory, so the repository of its worktrees is unknown",
                    main.display()
                ));
            }
            // The outer tree is no answer for a worktree inside it.
            let nested = dirs
                .windows(2)
                .take_while(|pair| pair[0] != tree)
                .find(|pair| {
                    pair[1].file_name().is_some_and(|name| name == ".worktrees")
                        && pair[0].join(".git").symlink_metadata().is_ok()
                });
            if let Some(pair) = nested {
                return Err(format!(
                    "{} is nested in the worktree {}; run from outside it",
                    pair[0].display(),
                    tree.display()
                ));
            }
            return Ok(Some((main.into(), Some(tree.into()))));
        }
    }
    for at in dirs {
        if let Ok(dotgit) = at.join(".git").symlink_metadata() {
            return Ok(dotgit.is_dir().then(|| (at.into(), None)));
        }
    }
    Ok(None)
}

/// `anchor` of the current directory. Err too when a link leads from a worktree to a directory
/// outside its main checkout's `.worktrees/`, whose repository the link's writer chose.
pub fn anchor_here() -> Result<Option<(PathBuf, Option<PathBuf>)>, String> {
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    // The shell's PWD keeps the links the path went through.
    let pwd = std::env::var_os("PWD").map(PathBuf::from);
    if let Some(logical) = &pwd {
        if let Some((main, Some(_))) = anchor(logical)? {
            // A PWD that no longer names cwd may be a link since deleted, or just left over by
            // a caller that moved elsewhere in the checkout.
            let holder = if same_place(logical, &cwd) {
                main.join(".worktrees")
            } else {
                main
            };
            if !holder
                .canonicalize()
                .is_ok_and(|holder| cwd.starts_with(holder))
            {
                return Err(format!(
                    "{} reaches {} through a link out of .worktrees/",
                    logical.display(),
                    cwd.display()
                ));
            }
        }
    }
    // A worker writes most of .git, links included: a shell that names a repository there by
    // its physical path shows no link, and one that went through a link there shows only PWD.
    let in_git = [Some(&cwd), pwd.as_ref()]
        .into_iter()
        .flatten()
        .find(|dir| dir.iter().any(|name| name == ".git"));
    if let Some(dir) = in_git {
        return Err(format!(
            "{} is inside a .git directory, where a worker can build a repository; run from outside it",
            dir.display()
        ));
    }
    anchor(&cwd)
}

fn repository_env(git_dir: &Path, common: &Path, tree: &Path) -> GitEnv {
    [
        ("GIT_DIR", git_dir),
        ("GIT_COMMON_DIR", common),
        ("GIT_WORK_TREE", tree),
    ]
    .map(|(key, path)| (key.into(), path.display().to_string()))
    .into()
}

/// The variables that hold git to the main checkout's own repository.
pub fn main_pin(main: &Path) -> Result<GitEnv, String> {
    let common = main.join(".git");
    let redirect = common.join("commondir");
    if redirect.symlink_metadata().is_ok() {
        return Err(format!(
            "{} exists, and git would read the config of the repository it names; remove it",
            redirect.display()
        ));
    }
    refuse_worktree_config(&common)?;
    Ok(repository_env(&common, &common, main))
}

/// The variables that hold git to `main`'s repository while it works on the worktree `tree`.
/// Err where `main_pin` does, and when the tree's git files do not point at its one admin dir
/// there. The variables still matter after that check, since a live worker can rewrite those
/// files during the run: they hold the config git reads, though not the refs.
pub fn worktree_pin(main: &Path, tree: &Path) -> Result<GitEnv, String> {
    main_pin(main)?;
    let common = main.join(".git");
    let admin = admin_dir(&common, tree).ok_or_else(|| {
        format!(
            "not exactly one directory of {}/worktrees names {}",
            common.display(),
            tree.display()
        )
    })?;
    let dotgit = tree.join(".git");
    let points_back = dotgit.symlink_metadata().is_ok_and(|kind| kind.is_file())
        && std::fs::read_to_string(&dotgit).is_ok_and(|text| {
            text.trim_end()
                .strip_prefix("gitdir: ")
                .is_some_and(|named| same_place(&tree.join(named), &admin))
        });
    if !points_back {
        return Err(format!(
            "{} does not point at {}",
            dotgit.display(),
            admin.display()
        ));
    }
    let commondir = admin.join("commondir");
    if !std::fs::read_to_string(&commondir)
        .is_ok_and(|text| same_place(&admin.join(text.trim_end()), &common))
    {
        return Err(format!(
            "{} does not point at {}",
            commondir.display(),
            common.display()
        ));
    }
    let mut env = repository_env(&admin, &common, tree);
    env.extend(neutral_config());
    Ok(env)
}

pub fn in_worker() -> bool {
    std::env::var_os("AGENT_WORKER").is_some_and(|worker| !worker.is_empty())
}

/// Pin this run's git calls to the repository the current directory's path names, or exit 1
/// with the reason it cannot. A worker session keeps its own view: it runs inside the sandbox.
pub fn pin_repository(command: &str) {
    if in_worker() {
        return;
    }
    let found = anchor_here().and_then(|found| match found {
        Some((main, Some(tree))) => worktree_pin(&main, &tree),
        Some((main, None)) => main_pin(&main),
        None => Ok(GitEnv::new()),
    });
    match found {
        Ok(env) => pin(env),
        Err(reason) => {
            eprintln!("claude-hooks {command}: {reason}");
            exit(1)
        }
    }
}

/// Run git in `dir` and return its stdout without the trailing newline, or None when it fails.
pub fn git(dir: impl AsRef<Path>, args: &[&str]) -> Option<String> {
    let out = git_command()
        .arg("-C")
        .arg(dir.as_ref())
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .trim_end_matches('\n')
            .to_owned()
    })
}

/// Lock `file` exclusively until it is closed, retrying for `wait` while another process holds
/// it. Ok(true) once locked, Ok(false) when another process still holds it after `wait`, and
/// Err when flock fails for another reason.
// Never a blocking flock: a worker can open the lead's state, and one that held a lock there
// would stall the lead for good.
#[allow(unsafe_code)]
pub fn lock_within(file: &File, wait: Duration) -> std::io::Result<bool> {
    let start = Instant::now();
    while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != ErrorKind::WouldBlock {
            return Err(error);
        }
        if start.elapsed() >= wait {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(true)
}

/// Claude Code's own directory: CLAUDE_CONFIG_DIR, else `.claude` under HOME.
pub fn claude_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(&std::env::var_os("HOME").unwrap_or_default()).join(".claude"))
}

/// The name Claude Code gives the directory `dir`'s transcripts and memory under `projects/`.
pub fn project_slug(dir: &Path) -> String {
    dir.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// 0 for a pid that can be signalled, else the errno of `kill -0`.
#[allow(unsafe_code)]
pub fn kill0(pid: &str) -> i32 {
    match pid.parse::<i32>() {
        Ok(pid) if pid > 0 && unsafe { libc::kill(pid, 0) } != 0 => std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::ESRCH),
        Ok(pid) if pid > 0 => 0,
        _ => libc::ESRCH,
    }
}

/// The `KEY=value` lines of `<dir>/.claude/project.env`.
pub struct Config(HashMap<String, String>);

/// The keys whose value a hook runs as a command.
const COMMAND_KEYS: [&str; 5] = [
    "FORMAT_FIX_CMD",
    "LINT_CMD",
    "TYPECHECK_CMD",
    "TEST_CMD",
    "INSTALL_CMD",
];

impl Config {
    /// The profile of `dir`; one that is not there reads as empty. Err names a file that is
    /// there and cannot be read, for a caller that only shows something or says it its own way.
    pub fn read(dir: impl AsRef<Path>) -> Result<Config, String> {
        let path = dir.as_ref().join(".claude/project.env");
        let error = match std::fs::read_to_string(&path) {
            Ok(text) => return Ok(Config::parse(&text)),
            Err(error) => error,
        };
        // A link that points nowhere also answers NotFound, and `.claude` may be a file, as
        // a Linux sandbox can leave one.
        let dangles = |at: &Path| at.is_symlink() && !at.exists();
        let missing = match error.kind() {
            ErrorKind::NotFound => !dangles(&path) && !path.parent().is_some_and(dangles),
            ErrorKind::NotADirectory => true,
            _ => false,
        };
        if missing {
            return Ok(Config::parse(""));
        }
        let path = path.display();
        Err(format!(
            "cannot read {path}: {error}. Make it a readable UTF-8 file."
        ))
    }

    /// `read`, for a caller that must not run on settings it cannot see: it exits 2.
    pub fn load(dir: impl AsRef<Path>) -> Config {
        Config::read(dir).unwrap_or_else(|reason| Config::refuse(&reason))
    }

    /// Stop on the Err of `read`. The repair is the user's: the shipped sandbox denies a
    /// session's writes to the file.
    pub fn refuse(reason: &str) -> ! {
        block(&format!(
            "{reason} Repair it in your own terminal; a worker asks the lead."
        ))
    }

    // The shell scripts source this file. Only plain assignments are read here: one
    // layer of quotes is dropped and nothing is expanded.
    pub fn parse(text: &str) -> Config {
        let mut values = HashMap::new();
        for line in text.lines() {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
            if line.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                let value = value.trim();
                let unquoted = ['"', '\'']
                    .iter()
                    .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))
                    .unwrap_or(value);
                values.insert(key.to_owned(), unquoted.to_owned());
            }
        }
        Config(values)
    }

    /// The profile of the main checkout of the repository holding `dir`, which no linked
    /// worktree's session can rewrite; `dir`'s own when git names no other checkout.
    pub fn load_main(dir: impl AsRef<Path>) -> Config {
        Config::read_main(dir).unwrap_or_else(|reason| Config::refuse(&reason))
    }

    /// `read` of the profile that `load_main` loads.
    pub fn read_main(dir: impl AsRef<Path>) -> Result<Config, String> {
        let dir = dir.as_ref();
        Config::read(Config::main_checkout(dir).as_deref().unwrap_or(dir))
    }

    /// The main checkout of the repository holding `dir`, where git names one.
    pub fn main_checkout(dir: &Path) -> Option<PathBuf> {
        git(
            dir,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .filter(|common| common.starts_with('/') && !common.contains('\n'))
        .and_then(|common| {
            let common = Path::new(&common);
            let parent = (common.file_name()? == ".git").then(|| common.parent())??;
            // Only git knows whether `<dir>` is the checkout of `<dir>/.git`: a bare clone or
            // core.worktree says no. A hook's variables would answer for its own checkout.
            let mut ask = git_command();
            ask.arg("-C").arg(parent);
            for var in [
                "GIT_DIR",
                "GIT_WORK_TREE",
                "GIT_COMMON_DIR",
                "GIT_INDEX_FILE",
            ] {
                ask.env_remove(var);
            }
            let out = ask.args(["rev-parse", "--show-toplevel"]).output().ok()?;
            let top = String::from_utf8_lossy(&out.stdout);
            (Path::new(top.trim_end_matches('\n')) == parent).then(|| parent.to_path_buf())
        })
    }

    /// The profile's own value of `key`, the environment not consulted.
    pub fn own(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// `TRACKER_ID_PATTERN`, held to a whole id; None when the file leaves it empty. Never from
    /// the environment: the session being checked could set it.
    pub fn id_pattern(&self) -> Result<Option<regex_lite::Regex>, String> {
        let pattern = self.own("TRACKER_ID_PATTERN").unwrap_or_default().trim();
        if pattern.is_empty() {
            return Ok(None);
        }
        // Compiled alone first: the group would otherwise close a stray parenthesis of its own.
        regex_lite::Regex::new(pattern)
            .and_then(|_| regex_lite::Regex::new(&format!("^(?:{pattern})$")))
            .map(Some)
            .map_err(|error| format!("TRACKER_ID_PATTERN is no regex: {error}"))
    }

    /// A key the file leaves out falls back to the environment, as sourcing does, except a
    /// command: the session that runs the hook could set it.
    pub fn get(&self, key: &str) -> String {
        let value = self.0.get(key).cloned();
        if COMMAND_KEYS.contains(&key) {
            return value.unwrap_or_default();
        }
        value
            .or_else(|| std::env::var(key).ok())
            .unwrap_or_default()
    }
}

/// The lead's state directory: AGENT_WORK, else one under HOME named for the main checkout of
/// the repository holding `dir`.
// Never under ~/.claude, which the sandbox protects even against an allowWrite entry.
pub fn agent_work(dir: impl AsRef<Path>) -> Option<PathBuf> {
    if let Some(work) = std::env::var_os("AGENT_WORK").filter(|work| !work.is_empty()) {
        return Some(work.into());
    }
    let common = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let checkout = Path::new(&common).parent()?.file_name()?;
    Some(
        Path::new(&std::env::var_os("HOME")?)
            .join(".agent-work")
            .join(checkout),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_key_left_out_of_the_profile_ignores_the_environment() {
        let empty = Config(HashMap::new());
        let keys = [
            "FORMAT_FIX_CMD",
            "LINT_CMD",
            "TYPECHECK_CMD",
            "TEST_CMD",
            "INSTALL_CMD",
        ];
        for key in keys {
            std::env::set_var(key, "planted");
            assert_eq!(empty.get(key), "", "{key}");
            std::env::remove_var(key);
        }
        std::env::set_var("WATCH_SECS", "7");
        assert_eq!(empty.get("WATCH_SECS"), "7");
        std::env::remove_var("WATCH_SECS");
    }

    #[test]
    fn ensure_dir_replaces_only_an_empty_file() {
        let root = std::env::temp_dir().join(format!("ensure-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (empty, full, linked) = (root.join("e"), root.join("f"), root.join("l"));
        std::fs::write(&empty, "").unwrap();
        std::fs::write(&full, "x").unwrap();
        std::os::unix::fs::symlink(&root, &linked).unwrap();
        assert!(ensure_dir(&empty).is_ok() && empty.is_dir());
        assert!(ensure_dir(&full).is_err() && full.is_file());
        assert!(ensure_dir(&linked).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_dir_lets_the_loser_of_a_race_find_the_folder_the_winner_made() {
        let root = std::env::temp_dir().join(format!("ensure-dir-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for round in 0..200 {
            let dir = root.join(round.to_string());
            // Odd rounds meet the empty file a worker's sandbox leaves, even ones a missing path.
            if round % 2 == 1 {
                std::fs::write(&dir, "").unwrap();
            }
            let start = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                let runs: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(|| {
                            start.wait();
                            ensure_dir(&dir)
                        })
                    })
                    .collect();
                for run in runs {
                    assert!(run.join().unwrap().is_ok(), "round {round}");
                }
            });
            assert!(dir.is_dir());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    // A descriptor flock rejects: a socket's on macOS, a path-only one on Linux.
    #[cfg(target_os = "macos")]
    fn unlockable() -> File {
        let (socket, _) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
        File::from(std::os::fd::OwnedFd::from(socket))
    }

    #[cfg(target_os = "linux")]
    fn unlockable() -> File {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open("/")
            .expect("a path-only descriptor")
    }

    #[test]
    fn a_lock_the_file_cannot_take_is_an_error_not_a_held_lock() {
        let locked = lock_within(&unlockable(), Duration::ZERO);
        assert!(locked.is_err(), "{locked:?}");
    }
}
