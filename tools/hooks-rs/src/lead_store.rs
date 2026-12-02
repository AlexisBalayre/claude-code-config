//! The lead's commands that name a worker's commits through the store of `pinned`: `store`, and
//! `verify <head>`, which gates a commit in a checkout of that store. Neither takes the trunk or
//! an object from the shared repository on trust.

use crate::common::{agent_work, anchor_here, main_pin, Config};
use crate::pinned::{self, Pinned};
use crate::ready_check::sha7;
use crate::{gate_lock, verify};
use std::path::PathBuf;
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

/// A file the tip adds that the checkout already has, ignored or not: `read-tree` would write
/// over an ignored one without a word.
fn in_the_way(main: &std::path::Path, added: &str) -> bool {
    added.lines().any(|path| {
        !matches!(
            main.join(path).symlink_metadata(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        )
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
            .env("GIT_COMMON_DIR", &lead.common);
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
    // Compared with what the store holds for the old commit: the index in the repository, which
    // a worker can write, can claim a file unchanged.
    let skip = [".worktrees".to_owned()];
    match lead.pinned.changes(main, &old, &skip) {
        Some(changed) if changed.is_empty() => {}
        Some(changed) => refuse(
            "trunk-update",
            &format!(
                "local changes: {}",
                changed.lines().collect::<Vec<_>>().join(", ")
            ),
        ),
        None => refuse("trunk-update", "git could not compare the checkout"),
    }
    if old == tip {
        println!("trunk-update: {trunk} is at {}", sha7(&tip));
        return;
    }
    let added = lead
        .pinned
        .read(&[
            "diff-tree",
            "-r",
            "--no-renames",
            "--name-only",
            "--diff-filter=A",
            &old,
            &tip,
        ])
        .unwrap_or_else(|| refuse("trunk-update", "git could not list the files to add"));
    if in_the_way(main, &added) {
        refuse(
            "trunk-update",
            "would overwrite a file the tip adds: move it first",
        )
    }
    // Objects first: a ref never names one the repository lacks.
    let objects = format!("refs/lead/{tip}");
    let delivered = shared()
        .args([
            "-c",
            "transfer.fsckObjects=true",
            "fetch",
            "--quiet",
            "--no-write-fetch-head",
        ])
        .args([
            "--no-tags",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
        ])
        .arg(lead.pinned.store())
        .arg(&objects)
        .status()
        .is_ok_and(|status| status.success());
    if !delivered {
        refuse("trunk-update", "could not copy the tip into the repository")
    }
    let index = lead
        .work
        .join(format!("trunk-index.{}", std::process::id()));
    let step = |args: &[&str]| {
        lead.pinned
            .command()
            .arg("-C")
            .arg(main)
            .args(["-c", "core.autocrlf=false"])
            .args(args)
            .env("GIT_WORK_TREE", main)
            .env("GIT_INDEX_FILE", &index)
            .stderr(std::process::Stdio::inherit())
            .status()
            .is_ok_and(|status| status.success())
    };
    // The index of the store's old tree, refreshed, then moved to the tip: it updates the files
    // from the store's objects alone.
    let moved = step(&["read-tree", &old])
        && step(&["update-index", "-q", "--refresh"])
        && step(&["read-tree", "-m", "-u", &old, &tip]);
    // Into place by a rename within the git directory, so the repository never holds half of it.
    let stage = lead
        .common
        .join(format!("index.trunk-update.{}", std::process::id()));
    let installed = moved
        && std::fs::copy(&index, &stage).is_ok()
        && std::fs::rename(&stage, lead.common.join("index")).is_ok()
        && shared()
            .args(["update-ref", "-m", "trunk-update", &branch, &tip, &old])
            .status()
            .is_ok_and(|status| status.success());
    let _ = std::fs::remove_file(&index);
    let _ = std::fs::remove_file(&stage);
    if !installed {
        eprintln!("trunk-update: failed partway: read `git status` before anything else");
        exit(1)
    }
    println!("trunk-update: {trunk} moved to {}", sha7(&tip));
}
