use crate::common::{agent_work, anchor_here, claude_dir, main_pin, pin, Config};
use crate::plugin_dirs::plugin_dir;
use crate::worker_launch::{bind, model_args, or_default, passed, template};
use crate::worker_tmux::Tmux;
use serde_json::{Map, Value};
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

/// The `lead-board` plugins that sessions hold under `dev-mods/<session id>/`.
fn dev_mod_boards() -> Vec<PathBuf> {
    let children = |dir: PathBuf| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
    };
    children(claude_dir().join("dev-mods"))
        .flat_map(children)
        .filter(|folder| {
            std::fs::read_to_string(folder.join(".claude-plugin/plugin.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .is_some_and(|manifest| manifest["name"] == "lead-board")
        })
        .collect()
}

/// The settings a lead starts with, as one line of JSON, from the templates of `main`, or why
/// they cannot be passed.
fn lead_settings(main: &Path) -> Result<String, String> {
    let file = "lead-settings.json";
    let text = template(
        main,
        file,
        include_str!(concat!(env!("WORKER_TEMPLATES"), "/lead-settings.json")),
    )?;
    let settings: Map<String, Value> =
        serde_json::from_str(&text).map_err(|error| format!("{file}: {error}"))?;
    // They go above the user's own settings from a file outside `.claude/`, so only the keys
    // that trim are taken (values are not checked): no hooks, no allow rule, no environment.
    for (key, value) in &settings {
        let narrows = match key.as_str() {
            "skillOverrides" | "enableArtifact" | "disableWorkflows" => true,
            "permissions" => value
                .as_object()
                .is_some_and(|rules| rules.keys().all(|rule| rule == "deny")),
            _ => false,
        };
        if !narrows {
            return Err(format!(
                "{file}: `{key}` holds more than skillOverrides, permissions.deny, enableArtifact and disableWorkflows"
            ));
        }
    }
    Ok(Value::Object(settings).to_string())
}

/// Replace this process with claude as the lead, in the main checkout.
pub fn lead(args: &[String]) {
    let (main, work) = enter("lead");
    let name = lead_name(&main);
    let mut claude = Command::new("claude");
    // The mod reads the inbox only in the session that claims this mark.
    claude.env("LEAD_SESSION", "launch");
    // Flags, not CLAUDE_CODE_PLUGIN_DIRS, which every claude this session starts would inherit.
    // `guards` holds the `/guards:lead` command the session starts on.
    for plugin in ["guards", "lead-board"] {
        if let Some(dir) = plugin_dir(&main, plugin, ".claude-plugin/plugin.json") {
            claude.arg("--plugin-dir").arg(dir);
        }
    }
    if !passed(args, "--settings") {
        let settings = lead_settings(&main).unwrap_or_else(|reason| {
            eprintln!("claude-hooks lead: {reason}");
            exit(2)
        });
        claude.arg("--settings").arg(settings);
    }
    match args.split_first() {
        Some((flag, rest)) if flag == "--continue" || flag == "-c" => {
            // The resumed session loads its own copy beside the checkout's, and the two split
            // the lead inbox between them.
            let copies = dev_mod_boards();
            if !copies.is_empty() {
                for copy in copies {
                    eprintln!(
                        "claude-hooks lead: a second lead-board in {}",
                        copy.display()
                    );
                }
                eprintln!(
                    "claude-hooks lead: delete each folder, or start a new lead with plain `lead`"
                );
                exit(2)
            }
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
                    "/guards:lead Read {} and continue the work it hands off.",
                    handoff.display()
                )
            } else {
                "/guards:lead".to_owned()
            };
            let config = Config::load(&main);
            // As for workers: the lead mostly relays, and the lead skill sends its hard calls
            // (an audit, a plan, a merge) to a stronger subagent.
            claude.args(model_args(&config, args, "LEAD_MODEL"));
            if !passed(args, "--autocompact") {
                claude.args([
                    "--autocompact",
                    &or_default(&config, "LEAD_AUTOCOMPACT", "200000"),
                ]);
            }
            eprintln!("claude-hooks lead: session {name} (workers reach it as AGENT_LEAD={name})");
            // The prompt first: after a variadic option it would be one more of its values.
            claude.args(["--name", &name, &prompt]).args(args);
        }
    }
    let error = claude.exec();
    eprintln!("claude-hooks lead: cannot run claude: {error}");
    exit(1)
}

/// Give the session a window named `watch` that runs `claude-hooks watch`. A window whose watch
/// has stopped beating (a hung or dead one) is replaced. A tmux failure only warns, as the session
/// is whole without it and `board` says so; a `project.env` that cannot be read stops the command.
fn add_watch(main: &Path, work: &Path, tmux: impl Fn() -> Command) {
    let listed = tmux()
        .args(["list-windows", "-t", "=workers", "-F", "#W"])
        .stderr(Stdio::null())
        .output();
    let Ok(listed) = listed.map(|out| String::from_utf8_lossy(&out.stdout).into_owned()) else {
        return;
    };
    if listed.lines().any(|name| name == "watch") {
        if !crate::watch::down(main, work) {
            return;
        }
        let _ = tmux()
            .args(["kill-window", "-t", "=workers:=watch"])
            .stderr(Stdio::null())
            .status();
    }
    let Ok(exe) = std::env::current_exe().and_then(|exe| exe.canonicalize()) else {
        eprintln!("claude-hooks workers: no watch window: cannot find the binary");
        return;
    };
    // Separate arguments: tmux runs them with no shell, and `env` hands the watch the state
    // directory and the cycle length this run resolved, not whatever the server's environment
    // holds.
    let started = tmux()
        .args(["new-window", "-d", "-t", "=workers:", "-n", "watch", "-c"])
        .arg(main)
        .args(["env"])
        .arg(format!("AGENT_WORK={}", work.display()))
        .arg(format!("WATCH_SECS={}", crate::watch::cycle_secs(main)))
        .arg(exe)
        .arg("watch")
        .status();
    if !started.is_ok_and(|status| status.success()) {
        eprintln!("claude-hooks workers: tmux started no watch window");
    }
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
    add_watch(&main, &work, tmux);
    let error = Tmux { socket }.attach().exec();
    eprintln!("claude-hooks workers: cannot run tmux: {error}");
    exit(1)
}
