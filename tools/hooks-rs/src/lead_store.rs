//! The lead's commands that name a worker's commits through the store of `pinned`: `store`, and
//! `verify <head>`, which gates a commit in a checkout of that store. Neither takes the trunk or
//! an object from the shared repository on trust.

use crate::common::{agent_work, anchor_here, main_pin, Config};
use crate::pinned::{self, Pinned};
use crate::ready_check::sha7;
use crate::{gate_lock, verify};
use std::collections::HashSet;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

pub(crate) fn refuse(command: &str, message: &str) -> ! {
    eprintln!("{command}: {message}");
    exit(2)
}

pub(crate) struct Lead {
    common: PathBuf,
    pub(crate) config: Config,
    pub(crate) work: PathBuf,
    pinned: Pinned,
}

/// The main checkout and the state directory of a lead's command, or the end of the run.
pub(crate) fn anchored(command: &str) -> (PathBuf, PathBuf) {
    if std::env::var_os("AGENT_WORKER").is_some_and(|worker| !worker.is_empty()) {
        refuse(command, "run it as the lead, not in a worker session")
    }
    let main = match anchor_here().unwrap_or_else(|reason| refuse(command, &reason)) {
        Some((main, None)) => main,
        _ => refuse(
            command,
            "run it from the main checkout, not inside .worktrees/",
        ),
    };
    // For its checks alone: a pin would follow the gates into the store's checkout.
    main_pin(&main).unwrap_or_else(|reason| refuse(command, &reason));
    // Absolute, since `verify` moves into its checkout.
    let work = agent_work(&main)
        .and_then(|work| std::path::absolute(work).ok())
        .unwrap_or_else(|| refuse(command, "no state directory: set AGENT_WORK"));
    (main, work)
}

impl Lead {
    /// The lead's view from its main checkout, or the end of the run.
    pub(crate) fn new(command: &str) -> Lead {
        let (main, work) = anchored(command);
        let common = main.join(".git");
        let pinned = Pinned::new(&common, &work)
            .unwrap_or_else(|| refuse(command, "could not set up the lead's store"));
        Lead {
            common,
            // `verify` keeps its own red line.
            config: if command == "verify" {
                verify::commands(Some(&main), &main)
            } else {
                Config::load(&main)
            },
            work,
            pinned,
        }
    }

    fn trunk(&self) -> String {
        Some(self.config.get("GIT_TRUNK"))
            .filter(|trunk| !trunk.is_empty())
            .unwrap_or_else(|| "main".into())
    }

    /// Origin's tip of the trunk, copied into the store.
    fn tip(&self, command: &str) -> String {
        let trunk = self.trunk();
        self.pinned
            .origin_tip(&trunk)
            .unwrap_or_else(|reason| refuse(command, &reason))
            .unwrap_or_else(|| refuse(command, &format!("origin has no branch {trunk}")))
    }

    /// The base to diff `head` from: where it left origin's trunk, or the empty tree when they
    /// share no commit, so that every file counts as changed. Copies both into the store.
    fn base(&self, command: &str, head: &str) -> String {
        // The trunk first: the head's copy then asks the shared store for the branch's own
        // objects alone.
        let tip = self.tip(command);
        if !self.pinned.fetch_local(head) {
            refuse(
                command,
                &format!("could not copy commit {head} into the lead's store"),
            )
        }
        self.pinned
            .read(&["merge-base", &tip, head])
            .or_else(|| {
                self.pinned
                    .read(&["hash-object", "-t", "tree", "/dev/null"])
            })
            .unwrap_or_else(|| refuse(command, "git could not name a base"))
    }
}

impl Lead {
    /// One read of the store, or `None`.
    pub(crate) fn read(&self, args: &[&str]) -> Option<String> {
        self.pinned.read(args)
    }

    /// As `read`, but the bytes as git printed them.
    pub(crate) fn read_bytes(&self, args: &[&str]) -> Option<Vec<u8>> {
        let out = self.pinned.command().args(args).output().ok()?;
        out.status.success().then_some(out.stdout)
    }

    pub(crate) fn store(&self) -> &Path {
        self.pinned.store()
    }

    /// The branch of the issue `issue` in the main checkout's repository, as `worker-launch`
    /// names it: `<WORKTREE_BRANCH_PREFIX>/issue-<N>` or `issue-<N>-<slug>`. It is the one such
    /// branch, or the end of the run.
    pub(crate) fn branch_of(&self, command: &str, issue: &str) -> String {
        let prefix = Some(self.config.get("WORKTREE_BRANCH_PREFIX"))
            .filter(|prefix| !prefix.is_empty())
            .unwrap_or_else(|| "feature".into());
        let key = format!("issue-{issue}");
        let heads = format!("refs/heads/{prefix}/{key}");
        let out = pinned::git()
            .env("GIT_DIR", &self.common)
            .env("GIT_COMMON_DIR", &self.common)
            .args(["for-each-ref", "--format=%(refname)", &heads])
            .arg(format!("{heads}-*"))
            .output();
        let listed = out
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_else(|| refuse(command, "git could not list the branches"));
        let found: Vec<&str> = listed
            .lines()
            .filter_map(|name| name.strip_prefix("refs/heads/"))
            .filter(|name| {
                name.strip_prefix(&format!("{prefix}/"))
                    .is_some_and(|rest| crate::worker_launch::belongs_to(rest, &key))
            })
            .collect();
        match found[..] {
            [branch] => branch.to_owned(),
            [] => refuse(command, &format!("no branch {prefix}/{key}")),
            _ => refuse(
                command,
                &format!("more than one branch of {key}: {}", found.join(" ")),
            ),
        }
    }

    /// The commit `branch` names in the main checkout's repository, or the end of the run.
    fn head(&self, command: &str, branch: &str) -> String {
        let out = pinned::git()
            .env("GIT_DIR", &self.common)
            .env("GIT_COMMON_DIR", &self.common)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/heads/{branch}^{{commit}}"))
            .output();
        out.ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
            .unwrap_or_else(|| refuse(command, &format!("no branch {branch}")))
    }
}

/// `audit <branch> [--terms <file>] [--text <file>]...`: one verdict line for the head, or one
/// line per hit and exit 1. `--terms` lists names to find as whole words, one a line, and each
/// `--text` file is PR text or a reply to read as the diff is.
pub fn audit(args: &[String]) {
    const USAGE: &str = "usage: claude-hooks audit <branch> [--terms <file>] [--text <file>]...";
    let [branch, options @ ..] = args else {
        refuse("audit", USAGE)
    };
    let (mut terms, mut texts) = (Vec::new(), Vec::new());
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        let (Some(file), true) = (options.next(), flag == "--terms" || flag == "--text") else {
            refuse("audit", USAGE)
        };
        // A PR text lies where a worker writes: a link there must not send the read elsewhere.
        let read = crate::common::read_nofollow(Path::new(file)).unwrap_or_else(|| {
            refuse("audit", &format!("{file}: cannot read it, or it is a link"))
        });
        if flag == "--terms" {
            let lines = read.lines().map(str::trim);
            terms.extend(lines.filter(|term| !term.is_empty()).map(str::to_owned));
        } else {
            texts.push((file.as_str(), read));
        }
    }
    let lead = Lead::new("audit");
    let (.., verdict) = audit_branch("audit", &lead, branch, &terms, &texts, false);
    println!("{}", verdict.join("\n"));
    exit(i32::from(!verdict[0].starts_with("AUDIT ok")))
}

/// The head and base of `branch`, and the audit's verdict lines over that range and the `texts`
/// (a file name and what it holds).
pub(crate) fn audit_branch(
    command: &str,
    lead: &Lead,
    branch: &str,
    terms: &[String],
    texts: &[(&str, String)],
    hide_terms: bool,
) -> (String, String, Vec<String>) {
    let head = lead.head(command, branch);
    let base = lead.base(command, &head);
    let read = |args: &[&str]| {
        lead.pinned
            .read(args)
            .unwrap_or_else(|| refuse(command, "git could not read the range"))
    };
    // No textconv, so a binary file stays binary whatever the lead's attributes, and no rename
    // detection or submodule log, so the numstat and the patch list the same files.
    let flags = [
        "-c",
        "core.quotePath=false",
        "-U0",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--no-prefix",
        "--submodule=short",
    ];
    // `command` is `diff` or `show`; `tail` names what it reads.
    let diff = |prefix: &str, audit: &mut crate::audit::Audit, command: &[&str], tail: &[&str]| {
        let run = |extra: &[&str]| {
            let (config, rest) = flags.split_at(2);
            // A deleted file adds no line, and a deleted binary is no binary hit.
            read(&[config, command, rest, &["--diff-filter=d"], extra, tail].concat())
        };
        let numstat = run(&["--numstat", "-z"]);
        audit.diff(prefix, &numstat, &run(&[]));
    };
    let range = format!("{base}...{head}");
    let ids = read(&["rev-list", "--reverse", &format!("{base}..{head}")]);
    // The lead's own identity is the one the repository's config names: a worker cannot write it.
    let own = {
        let settings = lead.pinned.repo_options(r"^user\.(name|email)$");
        let get = |key: &str| {
            let mut command = lead.pinned.command();
            command.args(&settings).args(["config", "--get", key]);
            command
                .output()
                .ok()
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        };
        match (get("user.name"), get("user.email")) {
            (Some(name), Some(email)) if !name.is_empty() && !email.is_empty() => {
                format!("{name} <{email}>")
            }
            _ => String::new(),
        }
    };
    let mut audit = crate::audit::Audit::labelled(terms, hide_terms);
    diff("", &mut audit, &["diff"], &[&range]);
    // Each commit a push publishes, not only their net: a merge against its own re-merge.
    for id in ids.lines() {
        let place = &id[..7.min(id.len())];
        // No signature check, whatever the lead's `log.showSignature`, and a root's own files.
        let show = [
            "show",
            "--diff-merges=remerge",
            "--no-show-signature",
            "--root",
            "--format=",
        ];
        diff(&format!("commit {place} "), &mut audit, &show, &[id]);
        audit.commit(place, &read(&["cat-file", "commit", id]), &own);
    }
    for (file, text) in texts {
        audit.text(file, text);
    }
    let verdict = audit.verdict(&head);
    (head, base, verdict)
}

/// Print where the lead reads `branch` from, with the ids its diffs take.
pub fn store(args: &[String]) {
    let [branch] = args else {
        refuse("store", "usage: claude-hooks store <branch>")
    };
    let lead = Lead::new("store");
    let head = lead.head("store", branch);
    let base = lead.base("store", &head);
    println!(
        "store: {}\nbase: {base}\nhead: {head}",
        lead.pinned.store().display()
    );
}

/// Run `verify <head> --run` with its whole output in a log of the state directory, print the
/// verdict line and the log's path, and exit with its status. With `test`, the run is the fast
/// lane: its log is `verify-<id>-test-<name>.log` and its green line is not a verify's verdict.
fn run_logged(work: &Path, head: &str, test: Option<&str>) -> ! {
    let test_args: Vec<&str> = test.map_or(Vec::new(), |name| vec!["--test", name]);
    let name = test.map_or(String::new(), |name| format!("-test-{name}"));
    let log = work
        .join("logs")
        .join(format!("verify-{}{name}.log", sha7(head)));
    let Ok(exe) = std::env::current_exe() else {
        exit(1)
    };
    let opened = crate::common::ensure_dir(&work.join("logs"))
        .and_then(|()| crate::common::open_nofollow(&log))
        .and_then(|file| Ok((file.try_clone()?, file)));
    let Ok((out, err)) = opened else {
        refuse(
            "verify",
            &format!("{}: cannot write the log", log.display()),
        )
    };
    let status = Command::new(exe)
        .args(["verify", head, "--run"])
        .args(&test_args)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .status();
    // Lossy: output that is not UTF-8 must not blank the verdict.
    let text = std::fs::read(&log)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let verdict = |prefix: &str| text.lines().rev().find(|line| line.starts_with(prefix));
    match status {
        Ok(status) if status.success() => {
            // The fast lane's line does not start with `verify: `: nothing was stamped.
            let line = match test {
                Some(name) => format!(
                    "fast lane: --test {name} passed on {}; not a verify, nothing stamped",
                    sha7(head)
                ),
                None => verdict("verify: tree ")
                    .unwrap_or("verify: green")
                    .to_owned(),
            };
            println!("{line}\nlog: {}", log.display());
            exit(0)
        }
        status => {
            let code = status.map_or(1, |status| {
                status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
            });
            eprintln!(
                "{}\nlog: {}",
                verdict("verify: ").unwrap_or("verify: red"),
                log.display()
            );
            exit(code)
        }
    }
}

/// `verify <head>`. It runs itself again under the store's gate lock, with `--locked`, since each
/// slot of that lock has one checkout and one build directory, both kept for its next run.
/// `verify <head> --test <binary>` runs that one cargo test binary and nothing else, and never
/// stamps a tree.
pub fn verify(args: &[String]) {
    let usage = "usage: claude-hooks verify [<commit id> [--test <test binary>]]";
    // The ticket's order, `--test <binary> <commit id>`, is the same run.
    let swapped;
    let args = match args {
        [flag, name, head] if flag == "--test" => {
            swapped = [head.clone(), flag.clone(), name.clone()];
            &swapped[..]
        }
        _ => args,
    };
    let Some((head, flags)) = args.split_first() else {
        refuse("verify", usage)
    };
    let (mut locked, mut logged, mut test) = (false, false, None);
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--run" => logged = true,
            "--locked" => (locked, logged) = (true, true),
            "--test" => {
                // Not a leading `-`: cargo would read it as an option.
                let name = flags.next().filter(|name| {
                    name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                });
                if test.is_some() || name.is_none() {
                    refuse("verify", "--test takes the name of one cargo test binary")
                }
                test = name;
            }
            _ => refuse("verify", usage),
        }
    }
    let test = test.map(String::as_str);
    if head.len() != 40 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        refuse("verify", "name the head by its full commit id")
    }
    let lead = Lead::new("verify");
    if !logged {
        run_logged(&lead.work, head, test)
    }
    let base = lead.base("verify", head);
    let Ok(exe) = std::env::current_exe() else {
        exit(1)
    };
    if !locked {
        let mut command = vec![
            exe.display().to_string(),
            "verify".into(),
            head.clone(),
            "--locked".into(),
        ];
        command.extend(
            test.into_iter()
                .flat_map(|name| ["--test", name])
                .map(String::from),
        );
        let label = format!("verify {}", sha7(head));
        let slots =
            gate_lock::slots(&lead.config).unwrap_or_else(|reason| refuse("verify", &reason));
        let store = lead.pinned.store().display().to_string();
        gate_lock::hold(&store, slots, label, &command)
    }

    // Runs side by side share no directory, and each slot's build stays warm for its next run.
    let verify = lead.work.join("verify");
    pinned::remove_leftover(&verify);
    let dir = match gate_lock::held_slot() {
        1 => verify,
        slot => verify.join(format!("slot-{slot}")),
    };
    let checkout = dir.join("tree");
    if !lead.pinned.checkout(&checkout, head) || std::env::set_current_dir(&checkout).is_err() {
        refuse("verify", &format!("could not check out {head}"))
    }
    // The gates find the checkout's repository by themselves.
    for name in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        std::env::remove_var(name);
    }
    std::env::set_var("CARGO_TARGET_DIR", dir.join("target"));
    let store = lead.pinned.store().to_path_buf();
    let main = Some(lead.pinned.main());
    verify::contain(&lead.config, &checkout, &[store], main, false);

    // A fresh checkout has no installed dependencies.
    let install = lead.config.get("INSTALL_CMD");
    let installed = install.is_empty()
        || crate::sandbox::command("bash")
            .args(["-c", &install])
            .status()
            .is_ok_and(|status| status.success());
    let checked = if let (true, Some(name)) = (installed, test) {
        // The fast lane: one test binary, never a stamp.
        let gate = format!("cd tools/hooks-rs && cargo test --release --locked --test {name}");
        verify::run_steps(&exe, &[gate])
    } else if installed {
        let stamps = lead.work.join("stamps");
        verify::gates(&exe, &lead.config, &base, head, &stamps, true)
            .and_then(|()| verify::record(&stamps, head))
    } else {
        eprintln!("verify: red: {install}");
        Err(1)
    };
    if let Err(code) = checked {
        verify::leave(code)
    }
    crate::sandbox::leave();
}

/// The repository's settings that decide whether a file counts as changed: its filters and how
/// it reads line endings, modes and links. A worker cannot write the config they come from.
const COMPARE_KEYS: &str = r"^(filter\..*|core\.(autocrlf|eol|safecrlf|ignorecase|filemode|symlinks|trustctime|checkstat))$";

/// Whether every file under `dir` is a path the tip deletes: nothing else, ignored or not, is
/// lost when `read-tree` clears the folder.
fn only_deleted(main: &Path, dir: &Path, gone: &HashSet<&str>) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().all(|entry| {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => only_deleted(main, &path, gone),
            Ok(_) => path
                .strip_prefix(main)
                .ok()
                .and_then(Path::to_str)
                .is_some_and(|rel| gone.contains(rel)),
            Err(_) => false,
        }
    })
}

/// Whether the checkout holds a file the tip adds, ignored or not: `read-tree` writes over an
/// ignored one without a word. A path the tip puts where it deletes others is not one when what
/// is on disk there is only what the tip deletes: a folder holding nothing but deleted files, a
/// deleted file where a folder is added, or the deleted file itself under another letter case.
fn in_the_way(main: &Path, added: &[String], deleted: &[String]) -> bool {
    use std::os::unix::fs::MetadataExt;
    let gone: HashSet<&str> = deleted.iter().map(String::as_str).collect();
    added.iter().any(|path| {
        match main.join(path).symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            // A file on disk where this path needs a folder: it is in the way unless it is a
            // file the tip deletes.
            Err(_) => !Path::new(path)
                .ancestors()
                .skip(1)
                .filter_map(|up| up.to_str())
                .any(|up| gone.contains(up)),
            Ok(meta) if meta.is_dir() => !only_deleted(main, &main.join(path), &gone),
            Ok(meta) => !deleted.iter().any(|old| {
                old.to_lowercase() == path.to_lowercase()
                    && main
                        .join(old)
                        .symlink_metadata()
                        .is_ok_and(|there| (there.dev(), there.ino()) == (meta.dev(), meta.ino()))
            }),
        }
    })
}

/// The filter drivers that the attributes of `source` name for `paths`, read through the store's
/// git on the checkout. `None` when git fails.
fn filter_drivers(
    pinned: &Pinned,
    options: &[String],
    source: &str,
    main: &Path,
    index: &Path,
    paths: &[String],
) -> Option<Vec<String>> {
    use std::io::Write;
    let mut child = pinned
        .command()
        .args(options)
        .arg(format!("--attr-source={source}"))
        .arg("-C")
        .arg(main)
        .args(["check-attr", "-z", "--stdin", "filter"])
        .env("GIT_WORK_TREE", main)
        .env("GIT_INDEX_FILE", index)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    // Written beside the read, so that neither pipe can fill and stop the other.
    let input: Vec<u8> = paths
        .iter()
        .flat_map(|path| path.bytes().chain(std::iter::once(0)))
        .collect();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    // Each answer is three NUL-ended fields: the path, the attribute, its value.
    let fields: Vec<&str> = text.split('\0').collect();
    let mut drivers: Vec<String> = fields
        .chunks(3)
        .filter_map(|answer| answer.get(2))
        .filter(|value| !value.is_empty() && !["unspecified", "unset", "set"].contains(value))
        .map(|value| (*value).to_owned())
        .collect();
    drivers.sort();
    drivers.dedup();
    Some(drivers)
}

/// `trunk-update`: bring the main checkout, on the trunk, to origin's tip by a fast-forward whose
/// files come from the lead's store. Nothing a worker wrote in the shared repository's objects,
/// commit graph or index decides what lands on disk.
pub fn trunk_update(args: &[String]) {
    if !args.is_empty() {
        refuse("trunk-update", "usage: claude-hooks trunk-update")
    }
    let lead = Lead::new("trunk-update");
    let (trunk, main) = (lead.trunk(), lead.common.parent().unwrap_or(&lead.common));
    let shared = || {
        let mut command = pinned::git();
        command
            .args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor="])
            .env("GIT_DIR", &lead.common)
            .env("GIT_COMMON_DIR", &lead.common)
            .env_remove("GIT_INDEX_FILE");
        command
    };
    let read = |args: &[&str]| {
        let out = shared().args(args).output().ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
    };
    let branch = format!("refs/heads/{trunk}");
    if read(&["symbolic-ref", "-q", "HEAD"]).as_deref() != Some(&branch) {
        refuse("trunk-update", &format!("not on {trunk}"))
    }
    // The tip first, as `Lead::base` does: the old commit is its ancestor, so the store then
    // holds it already, and a shallow or blobless clone is never asked for what it lacks.
    let tip = lead.tip("trunk-update");
    let old = read(&["rev-parse", "--verify", "-q", &branch])
        .filter(|old| lead.pinned.fetch_local(old))
        .unwrap_or_else(|| refuse("trunk-update", &format!("cannot read {trunk} whole")));
    if !lead.pinned.is_ancestor(&old, &tip) {
        refuse(
            "trunk-update",
            &format!(
                "not a fast-forward: {trunk} is not behind origin's {}",
                sha7(&tip)
            ),
        )
    }
    // The store's git on the checkout's files, through an index of the lead's own: the one in
    // the repository, which a worker can write, could claim a file unchanged. The old commit's
    // attributes decide how a file is read in the compare, the tip's how it is written in the
    // move, and the repository's own filter and line-ending settings come along.
    let index = lead
        .work
        .join(format!("trunk-index.{}", std::process::id()));
    let options = lead.pinned.repo_options(COMPARE_KEYS);
    let run_with = |source: &str, args: &[&str]| -> Option<String> {
        let out = lead
            .pinned
            .command()
            .args(&options)
            .arg(format!("--attr-source={source}"))
            .arg("-C")
            .arg(main)
            .args(args)
            .env("GIT_WORK_TREE", main)
            .env("GIT_INDEX_FILE", &index)
            .stderr(std::process::Stdio::inherit())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let run = |args: &[&str]| run_with(&old, args);
    // The index file goes before the run ends, whatever the way out.
    let stop = |reason: &str| -> ! {
        let _ = std::fs::remove_file(&index);
        refuse("trunk-update", reason)
    };
    // A clean filter runs in the store during the compare. One that needs a key or data the
    // store lacks (git-crypt's) fails there or hashes other bytes, so a refusal in the compare
    // says so when the old commit's attributes name a driver with a clean command.
    let clean_note = |paths: &[String]| -> &'static str {
        let drivers = filter_drivers(&lead.pinned, &options, &old, main, &index, paths);
        // A process filter runs for the clean direction as well.
        let cleans = |driver: &String| {
            ["clean", "process"]
                .iter()
                .any(|key| read(&["config", "--get", &format!("filter.{driver}.{key}")]).is_some())
        };
        if drivers.unwrap_or_default().iter().any(cleans) {
            " (a clean filter applies, and one that needs a key or data the store lacks, such as git-crypt's, cannot vouch for the files here: compare by hand and move the checkout by hand)"
        } else {
            ""
        }
    };
    let split = |text: &str| -> Vec<String> {
        let paths = text.split('\0').filter(|path| !path.is_empty());
        paths.map(str::to_owned).collect()
    };
    let compared = run(&["read-tree", &old])
        .and_then(|_| run(&["update-index", "-q", "--refresh"]))
        .and_then(|_| {
            let args = ["diff-index", "-z", "--name-only", "--ignore-submodules=all"];
            run(&[&args[..], &[&old]].concat())
        });
    let Some(changed) = compared.map(|text| split(&text)) else {
        let tracked = lead
            .pinned
            .read(&["ls-tree", "-r", "-z", "--name-only", &old])
            .map(|text| split(&text))
            .unwrap_or_default();
        stop(&format!(
            "git could not compare the checkout{}",
            clean_note(&tracked)
        ))
    };
    if !changed.is_empty() {
        stop(&format!(
            "local changes: {}{}",
            changed.join(", "),
            clean_note(&changed)
        ))
    }
    if old == tip {
        let _ = std::fs::remove_file(&index);
        println!("trunk-update: {trunk} is at {}", sha7(&tip));
        return;
    }
    // NUL-separated, so that no name is quoted or split.
    let names = |filter: &str| -> Vec<String> {
        let args = ["diff-tree", "-r", "-z", "--no-renames", "--name-only"];
        let out = lead
            .pinned
            .read(&[&args[..], &[filter, &old, &tip]].concat());
        let out = out.unwrap_or_else(|| stop("git could not list the files to change"));
        let paths = out.split('\0').filter(|path| !path.is_empty());
        paths.map(str::to_owned).collect()
    };
    if in_the_way(main, &names("--diff-filter=A"), &names("--diff-filter=D")) {
        stop("would overwrite a file the tip adds: move it first")
    }
    // A smudge or process filter would run against the store, which has neither the filter's
    // data (LFS objects, git-crypt's key) nor a remote to fetch it from. Only a file the tip
    // adds or changes is written, so only a filter that an attribute names for one of them, in
    // the tip's attributes or the old commit's, counts.
    // A symlink or submodule that becomes a file is a type change, `T`, not a modification.
    let touched = names("--diff-filter=AMT");
    for source in [&tip, &old] {
        let drivers = filter_drivers(&lead.pinned, &options, source, main, &index, &touched);
        let drivers = drivers.unwrap_or_else(|| stop("git could not read the attributes"));
        let smudges = |driver: &String| {
            ["smudge", "process"]
                .iter()
                .any(|key| read(&["config", "--get", &format!("filter.{driver}.{key}")]).is_some())
        };
        if drivers.iter().any(smudges) {
            stop("a smudge or process filter applies to a file the tip changes: move the checkout by hand")
        }
    }
    // Objects first: a ref never names one the repository lacks.
    let delivered = shared()
        .args([
            "-c",
            "transfer.fsckObjects=true",
            "fetch",
            "--quiet",
            "--no-write-fetch-head",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
        ])
        .arg(lead.pinned.store())
        .arg(format!("refs/lead/{tip}"))
        .status()
        .is_ok_and(|status| status.success());
    if !delivered {
        stop("could not copy the tip into the repository")
    }
    // The files, from the store's objects alone; then the ref, from the commit read; then the
    // repository's index, which git writes under its own lock.
    let moved = run_with(&tip, &["read-tree", "-m", "-u", &old, &tip]).is_some()
        && shared()
            .args(["update-ref", "-m", "trunk-update", &branch, &tip, &old])
            .status()
            .is_ok_and(|status| status.success())
        && shared()
            .args(["read-tree", &tip])
            .status()
            .is_ok_and(|status| status.success());
    let _ = std::fs::remove_file(&index);
    if !moved {
        eprintln!("trunk-update: failed after the checks: read `git status` before anything else");
        exit(1)
    }
    println!("trunk-update: {trunk} moved to {}", sha7(&tip));
}

#[cfg(test)]
mod tests {
    use super::in_the_way;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_file_the_tip_puts_where_it_deletes_a_folder_is_not_in_the_way() {
        let dir = std::env::temp_dir().join(format!("tu-way-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("x")).unwrap();
        std::fs::write(dir.join("x/f"), "").unwrap();
        assert!(!in_the_way(&dir, &names(&["x"]), &names(&["x/f"])));
        assert!(in_the_way(&dir, &names(&["x/f"]), &names(&[])));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_holding_more_than_the_deleted_files_is_in_the_way() {
        let dir = std::env::temp_dir().join(format!("tu-way-more-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("x/sub")).unwrap();
        std::fs::write(dir.join("x/f"), "").unwrap();
        std::fs::write(dir.join("x/sub/g"), "").unwrap();
        let deleted = names(&["x/f", "x/sub/g"]);
        assert!(!in_the_way(&dir, &names(&["x"]), &deleted));
        // An ignored or untracked file beside them would be removed with the folder.
        std::fs::write(dir.join("x/local.env"), "").unwrap();
        assert!(in_the_way(&dir, &names(&["x"]), &deleted));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_deleted_file_where_a_folder_is_added_is_not_in_the_way() {
        let dir = std::env::temp_dir().join(format!("tu-way-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("x"), "").unwrap();
        assert!(!in_the_way(&dir, &names(&["x/f"]), &names(&["x"])));
        assert!(in_the_way(&dir, &names(&["x/f"]), &names(&["y"])));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_same_name_in_another_letter_case_is_in_the_way_unless_it_is_the_deleted_file() {
        let dir = std::env::temp_dir().join(format!("tu-way-case-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Readme"), "").unwrap();
        // On a case-insensitive disk `README` is `Readme` itself; on another it is absent.
        assert!(!in_the_way(&dir, &names(&["README"]), &names(&["Readme"])));
        if !dir.join("README").exists() {
            // A case-sensitive disk: an ignored `README` beside `Readme` is lost to the tip's.
            std::fs::write(dir.join("README"), "").unwrap();
            assert!(in_the_way(&dir, &names(&["README"]), &names(&["Readme"])));
        }
        // A different file the tip does not delete is in the way.
        std::fs::write(dir.join("Other"), "").unwrap();
        assert!(in_the_way(&dir, &names(&["Other"]), &names(&["Readme"])));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
