//! The lead's commands that name a worker's commits through the store of `pinned`: `store`, and
//! `verify <head>`, which gates a commit in a checkout of that store. Neither takes the trunk or
//! an object from the shared repository on trust.

use crate::common::{agent_work, anchor_here, main_pin, Config};
use crate::pinned::{self, Pinned};
use crate::ready_check::sha7;
use crate::{gate_lock, verify};
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

fn refuse(command: &str, message: &str) -> ! {
    eprintln!("{command}: {message}");
    exit(2)
}

struct Lead {
    common: PathBuf,
    config: Config,
    work: PathBuf,
    pinned: Pinned,
}

impl Lead {
    /// The lead's view from its main checkout, or the end of the run.
    fn new(command: &str) -> Lead {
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
        let common = main.join(".git");
        let pinned = Pinned::new(&common, &work)
            .unwrap_or_else(|| refuse(command, "could not set up the lead's store"));
        Lead {
            common,
            config: Config::load(&main),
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

/// Print where the lead reads `branch` from, with the ids its diffs take.
pub fn store(args: &[String]) {
    let [branch] = args else {
        refuse("store", "usage: claude-hooks store <branch>")
    };
    let lead = Lead::new("store");
    let out = pinned::git()
        .env("GIT_DIR", &lead.common)
        .env("GIT_COMMON_DIR", &lead.common)
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/heads/{branch}^{{commit}}"))
        .output();
    let Some(head) = out
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
    else {
        refuse("store", &format!("no branch {branch}"))
    };
    let base = lead.base("store", &head);
    println!(
        "store: {}\nbase: {base}\nhead: {head}",
        lead.pinned.store().display()
    );
}

/// `verify <head>`. It runs itself again under the store's gate lock, with `--locked`, since each
/// slot of that lock has one checkout and one build directory.
pub fn verify(args: &[String]) {
    let (head, locked) = match args {
        [head] => (head, false),
        [head, flag] if flag == "--locked" => (head, true),
        _ => refuse("verify", "usage: claude-hooks verify [<commit id>]"),
    };
    if head.len() != 40 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        refuse("verify", "name the head by its full commit id")
    }
    let lead = Lead::new("verify");
    let base = lead.base("verify", head);
    let Ok(exe) = std::env::current_exe() else {
        exit(1)
    };
    if !locked {
        let command = [
            exe.display().to_string(),
            "verify".into(),
            head.clone(),
            "--locked".into(),
        ];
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

    // A fresh checkout has no installed dependencies.
    let install = lead.config.get("INSTALL_CMD");
    let installed = install.is_empty()
        || Command::new("bash")
            .args(["-c", &install])
            .status()
            .is_ok_and(|status| status.success());
    let checked = if installed {
        verify::gates(&exe, &lead.config, &base, head)
            .and_then(|()| verify::record(&lead.work.join("stamps"), head))
    } else {
        eprintln!("verify: red: {install}");
        Err(1)
    };
    lead.pinned.remove_checkout(&checkout);
    if let Err(code) = checked {
        exit(code)
    }
}

/// The repository's settings that decide whether a file counts as changed: its filters and how
/// it reads line endings, modes and links. A worker cannot write the config they come from.
const COMPARE_KEYS: &str = r"^(filter\..*|core\.(autocrlf|eol|safecrlf|ignorecase|filemode|symlinks|trustctime|checkstat))$";

/// Whether the checkout holds a file the tip adds, ignored or not: `read-tree` writes over an
/// ignored one without a word. A path the tip puts where it deletes another (a file for a
/// folder, a folder for a file, or the same name in other letter case) is not one.
fn in_the_way(main: &Path, added: &[String], deleted: &[String]) -> bool {
    let gone: Vec<String> = deleted.iter().map(|path| path.to_lowercase()).collect();
    added.iter().any(|path| {
        let low = path.to_lowercase();
        let replaced = gone.iter().any(|old| {
            low == *old
                || low.starts_with(&format!("{old}/"))
                || old.starts_with(&format!("{low}/"))
        });
        let absent = matches!(
            main.join(path).symlink_metadata(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        !replaced && !absent
    })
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
    // Only a ref's own value: whether it is a commit is the store's to say once it holds it.
    let old = read(&["rev-parse", "--verify", "-q", &branch])
        .filter(|old| lead.pinned.fetch_local(old))
        .unwrap_or_else(|| refuse("trunk-update", &format!("cannot read {trunk} whole")));
    let tip = lead.tip("trunk-update");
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
    // attributes decide how a file is read, and the repository's own filter and line-ending
    // settings come along.
    let index = lead
        .work
        .join(format!("trunk-index.{}", std::process::id()));
    let mut options = lead.pinned.repo_options(COMPARE_KEYS);
    options.push(format!("--attr-source={old}"));
    let run = |args: &[&str]| -> Option<String> {
        let out = lead
            .pinned
            .command()
            .args(&options)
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
    // The index file goes before the run ends, whatever the way out.
    let stop = |reason: &str| -> ! {
        let _ = std::fs::remove_file(&index);
        refuse("trunk-update", reason)
    };
    let changed = run(&["read-tree", &old])
        .and_then(|_| run(&["update-index", "-q", "--refresh"]))
        .and_then(|_| run(&["diff-index", "--name-only", "--ignore-submodules=all", &old]))
        .unwrap_or_else(|| stop("git could not compare the checkout"));
    if !changed.is_empty() {
        stop(&format!(
            "local changes: {}",
            changed.lines().collect::<Vec<_>>().join(", ")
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
    let moved = run(&["read-tree", "-m", "-u", &old, &tip]).is_some()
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
}
