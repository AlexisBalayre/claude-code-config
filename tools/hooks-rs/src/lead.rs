use crate::common::{agent_work, anchor_here, main_pin, pin};
use crate::worker_launch::bind;
use crate::worker_tmux::Tmux;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

/// Move to the main checkout above the current directory, and return it with its state
/// directory, or exit 2.
// Found by path: a worker writes its worktree's git files, and would otherwise choose where
// the user's unsandboxed claude starts.
fn enter(command: &str) -> (PathBuf, PathBuf) {
    let fail = |reason: String| -> ! {
        eprintln!("claude-hooks {command}: {reason}");
        exit(2)
    };
    let Some((main, _)) = anchor_here().unwrap_or_else(|reason| fail(reason)) else {
        fail("run it inside the main checkout or one of its .worktrees/".to_owned())
    };
    pin(main_pin(&main).unwrap_or_else(|reason| fail(reason)));
    if let Err(error) = std::env::set_current_dir(&main) {
        fail(format!("{}: {error}", main.display()))
    }
    // What claude and the tmux server read as their directory.
    std::env::set_var("PWD", &main);
    let work =
        agent_work(&main).unwrap_or_else(|| fail("no state directory: set AGENT_WORK".to_owned()));
    (main, work)
}

/// The lead session's name, which differs between checkouts with different folder names: a send
/// by name reaches any session of the account with it. Made of what `AGENT_LEAD` accepts.
fn lead_name(main: &Path) -> String {
    let folder: String = main
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    if folder.is_empty() {
        "lead".to_owned()
    } else {
        format!("lead-{folder}")
    }
}

/// Replace this process with claude as the lead, in the main checkout.
pub fn lead(args: &[String]) {
    let (main, work) = enter("lead");
    let name = lead_name(&main);
    let mut claude = Command::new("claude");
    // A flag, not CLAUDE_CODE_PLUGIN_DIRS, which every claude this session starts would inherit.
    let board = main.join(".claude/mods/lead-board");
    if board.join(".claude-plugin/plugin.json").is_file() {
        claude.arg("--plugin-dir").arg(board);
    }
    match args.split_first() {
        Some((flag, rest)) if flag == "--continue" || flag == "-c" => {
            eprintln!(
                "claude-hooks lead: resuming the last session, which keeps its own name (a new lead is named {name})"
            );
            claude.arg("--continue").args(rest);
        }
        _ => {
            let handoff = work.join("lead-handoff.md");
            // A sandbox that binds over a missing denied path can leave an empty file.
            let prompt = if std::fs::metadata(&handoff).is_ok_and(|file| file.len() > 0) {
                format!(
                    "/lead Read {} and continue the work it hands off.",
                    handoff.display()
                )
            } else {
                "/lead".to_owned()
            };
            eprintln!("claude-hooks lead: session {name} (workers reach it as AGENT_LEAD={name})");
            // The prompt first: after a variadic option it would be one more of its values.
            claude.args(["--name", &name, &prompt]).args(args);
        }
    }
    let error = claude.exec();
    eprintln!("claude-hooks lead: cannot run claude: {error}");
    exit(1)
}

/// Attach to the tmux session `workers`, creating it with the template's look when there is
/// none.
pub fn workers(args: &[String]) {
    if !args.is_empty() {
        eprintln!("usage: claude-hooks workers");
        exit(2)
    }
    let (main, work) = enter("workers");
    let launch = work.join("launch");
    // Physical, as worker-launch writes it into the same tmux.conf.
    let work = std::fs::create_dir_all(&launch)
        .and_then(|()| work.canonicalize())
        .unwrap_or_else(|error| {
            eprintln!("claude-hooks workers: {}: {error}", launch.display());
            exit(2)
        });
    let socket = work.join("tmux.sock");
    // No LC_ALL here, unlike worker-tmux's own calls: the server this starts would hand it to
    // every window.
    let tmux = || {
        let mut command = Command::new("tmux");
        command.arg("-S").arg(&socket).env_remove("TMUX");
        command
    };
    let open = tmux()
        .args(["has-session", "-t", "=workers"])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !open {
        // The server hands its environment to every window, and the claude of a worker does not
        // start with a Claude session's.
        if std::env::var("CLAUDECODE").is_ok_and(|value| value == "1") {
            eprintln!("claude-hooks workers: no workers session is open: start it in a terminal of your own, outside any Claude session");
            exit(2)
        }
        // Detached, so the template loads over the user's own tmux.conf before they look.
        let created = tmux()
            .args(["new-session", "-d", "-s", "workers", "-c"])
            .arg(&main)
            .status();
        if !created.is_ok_and(|status| status.success()) {
            eprintln!("claude-hooks workers: tmux started no workers session");
            exit(1)
        }
        let filled = std::env::current_exe()
            .and_then(|exe| exe.canonicalize())
            .map_err(|error| error.to_string())
            .and_then(|exe| {
                bind(
                    &main,
                    &work.display().to_string(),
                    &exe.display().to_string(),
                    tmux(),
                )
            });
        if let Err(why) = filled {
            eprintln!("claude-hooks workers: no worker status line or key bindings: {why}");
        }
    }
    let error = Tmux { socket }.attach().exec();
    eprintln!("claude-hooks workers: cannot run tmux: {error}");
    exit(1)
}
