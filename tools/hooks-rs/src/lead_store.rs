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

    /// The base to diff `head` from: where it left origin's trunk, or the empty tree when they
    /// share no commit, so that every file counts as changed. Copies both into the store.
    fn base(&self, command: &str, head: &str) -> String {
        let trunk = Some(self.config.get("GIT_TRUNK"))
            .filter(|trunk| !trunk.is_empty())
            .unwrap_or_else(|| "main".into());
        // The trunk first: the head's copy then asks the shared store for the branch's own
        // objects alone.
        let tip = self
            .pinned
            .origin_tip(&trunk)
            .unwrap_or_else(|reason| refuse(command, &reason))
            .unwrap_or_else(|| refuse(command, &format!("origin has no branch {trunk}")));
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
    pinned::remove_leftover(&dir);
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
