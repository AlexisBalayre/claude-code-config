//! The lead's commands that name a worker's commits through the store of `pinned`: `store`, and
//! `verify <head>`, which gates a commit in a checkout of that store. Neither takes the trunk or
//! an object from the shared repository on trust.

use crate::common::{agent_work, anchor_here, main_pin, Config};
use crate::pinned::{self, Pinned};
use crate::ready_check::sha7;
use crate::{gate_lock, verify};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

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

impl Lead {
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
    let head = lead.head("audit", branch);
    let base = lead.base("audit", &head);
    let read = |args: &[&str]| {
        lead.pinned
            .read(args)
            .unwrap_or_else(|| refuse("audit", "git could not read the range"))
    };
    let range = format!("{base}...{head}");
    let quote = ["-c", "core.quotePath=false"];
    let diff = |extra: &[&str]| {
        let mut args = [&quote[..], &["diff", "-U0", "--no-color", "--no-ext-diff"]].concat();
        args.extend_from_slice(extra);
        args.push(&range);
        read(&args)
    };
    let patch = diff(&["--no-prefix"]);
    let names = diff(&["--name-only", "-z"]);
    // `-z` ends each message with a NUL, which a message cannot hold.
    let log = read(&[
        "log",
        "--no-show-signature",
        "-z",
        "--format=%h%n%an <%ae>%n%cn <%ce>%n%B",
        &format!("{base}..{head}"),
    ]);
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
    let mut audit = crate::audit::Audit::new(&terms);
    audit.diff(&patch);
    audit.names(&names);
    for message in log.split('\0').filter(|message| !message.is_empty()) {
        let mut parts = message.splitn(4, '\n');
        let (id, author, committer) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
        );
        for (role, who) in [("author", author), ("committer", committer)] {
            if who != own {
                audit.text(&format!("commit {id} {role}"), who);
            }
        }
        audit.text(&format!("commit {id}"), parts.next().unwrap_or(""));
    }
    for (file, text) in &texts {
        audit.text(file, text);
    }
    let verdict = audit.verdict(&head);
    println!("{}", verdict.join("\n"));
    exit(i32::from(!verdict[0].starts_with("AUDIT ok")))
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
/// verdict line and the log's path, and exit with its status.
fn run_logged(work: &Path, head: &str) -> ! {
    let log = work.join("logs").join(format!("verify-{}.log", sha7(head)));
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
            println!(
                "{}\nlog: {}",
                verdict("verify: tree ").unwrap_or("verify: green"),
                log.display()
            );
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
/// slot of that lock has one checkout and one build directory.
pub fn verify(args: &[String]) {
    let (head, locked, logged) = match args {
        [head] => (head, false, false),
        [head, flag] if flag == "--run" => (head, false, true),
        [head, flag] if flag == "--locked" => (head, true, true),
        _ => refuse("verify", "usage: claude-hooks verify [<commit id>]"),
    };
    if head.len() != 40 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        refuse("verify", "name the head by its full commit id")
    }
    let lead = Lead::new("verify");
    if !logged {
        run_logged(&lead.work, head)
    }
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
