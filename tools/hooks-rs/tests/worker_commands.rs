//! Every command the tooling hands a worker, run through every Bash hook a worker session wires.
//! A hook's own tests pass alone; this is the one place where a hook meets the commands another
//! part of the tooling writes (#304: the secrets guard refused the merge command, #290: a
//! leading `!` that the prompt strips). A command the tooling hands a worker is one more row of
//! `rows`.
mod common;

use common::{executable, git, hook, merge_fixture, run, write, TempDir};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

const BASE_SETTINGS: &str = include_str!("../../../.claude/settings.json");
const SETTINGS: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/worker-settings.json"));
const PROMPT: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/worker-prompt.md"));
const BINDINGS: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/workers.tmux.conf"));
const GUARDS: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/../hooks/hooks.json"));
const WORKER: &str = "w5-1";
const BRANCH: &str = "feature/issue-1";
const PUSH_URL: &str = "git@host.example:acme/tool.git";

// The launcher runs the worker through tmux and reads the issue's title with gh: both are fakes
// that let it write the worker's settings file and start a stub claude.
const TMUX: &str = r#"#!/bin/sh
shift 2
case $1 in
  list-windows) cat "$FAKE/windows" 2>/dev/null; exit 0 ;;
  list-panes) cat "$FAKE/panes" 2>/dev/null; exit 0 ;;
  new-window)
    while [ "$1" != -- ]; do [ "$1" = -c ] && { cd "$2" || exit 1; }; shift; done; shift
    seen=; for a; do shift; [ "$a" = ";" ] && seen=1; [ -n "$seen" ] || set -- "$@" "$a"; done
    "$@" > /dev/null; echo '%7 %7 0' >> "$FAKE/panes"; echo %7 ;;
  display-message) echo 0 ;;
  *) exit 0 ;;
esac
"#;
const GH: &str = "#!/bin/sh\necho '{\"title\":\"Fix the thing;\"}'\n";
const CLAUDE: &str = "#!/bin/sh\nexit 0\n";

/// What a worker session wires: the hooks of the guards plugin, of the project settings and of the
/// settings file the launcher writes, as (event, matcher, command).
struct Wiring {
    hooks: Vec<(String, String, String)>,
    tree: String,
    work: String,
}

fn collect(settings: &Value, into: &mut Vec<(String, String, String)>) {
    for event in ["PreToolUse", "PermissionRequest"] {
        for group in settings["hooks"][event].as_array().into_iter().flatten() {
            let matcher = group["matcher"].as_str().unwrap_or("*");
            // A matcher is a list of tool names split on `|`, or `*` for every tool.
            if matcher != "*" && !matcher.split('|').any(|name| name == "Bash") {
                continue;
            }
            for entry in group["hooks"].as_array().into_iter().flatten() {
                let command = entry["command"].as_str().expect("a hook command");
                into.push((event.to_owned(), matcher.to_owned(), command.to_owned()));
            }
        }
    }
}

/// Launch worker `w5-1` on a fixture the way the lead does and read the hooks it wires.
fn wiring(tmp: &TempDir) -> Wiring {
    let root = tmp.path().canonicalize().expect("a physical temp path");
    let (repo, work) = (root.join("repo"), root.join("work"));
    let origin = root.join("origin.git").display().to_string();
    git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    git(&root, &["init", "-q", "-b", "main", "repo"]);
    git(&repo, &["remote", "add", "origin", &origin]);
    write(&repo.join("f"), "a\n");
    git(&repo, &["add", "f"]);
    git(&repo, &["commit", "-qm", "a"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    git(&repo, &["remote", "set-url", "--push", "origin", PUSH_URL]);
    write(&repo.join(".claude/worker/worker-settings.json"), SETTINGS);
    write(&repo.join(".claude/worker/worker-prompt.md"), PROMPT);
    write(&repo.join(".claude/worker/workers.tmux.conf"), BINDINGS);
    for (name, text) in [("tmux", TMUX), ("gh", GH), ("claude", CLAUDE)] {
        executable(&root.join("bin").join(name), text);
    }
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            BRANCH,
            ".worktrees/issue-1-own",
        ],
    );
    let tree = repo.join(".worktrees/issue-1-own");
    for dir in [&repo, &tree] {
        let copy = dir.join(".claude/bin/claude-hooks");
        std::fs::create_dir_all(copy.parent().expect("a bin dir")).expect("create bin");
        std::fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), copy).expect("copy the binary");
    }
    let path = common::path_with(&[&root.join("bin")]);
    let out = run(
        hook("worker-launch")
            .arg(WORKER)
            .current_dir(&repo)
            .env("PATH", path)
            .env("HOME", root.join("home"))
            .env("AGENT_WORK", &work)
            .env("AGENT_LEAD", "lead")
            .env("FAKE", &root),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    // The lead's approved plan, which is the go for a push of the worker's own branch.
    write(
        &work.join("approved-plans"),
        &format!("{BRANCH} {PUSH_URL}\n"),
    );
    // worker-secrets reads the file a comment row names.
    write(&work.join(format!("handoffs/{WORKER}-pr.md")), "## Goal\n");
    let launched = std::fs::read_to_string(work.join(format!("launch/{WORKER}.settings.json")))
        .expect("the launcher's settings file");
    let mut hooks = Vec::new();
    for settings in [GUARDS, BASE_SETTINGS, &launched] {
        collect(
            &serde_json::from_str(settings).expect("the wired settings"),
            &mut hooks,
        );
    }
    Wiring {
        hooks,
        tree: tree.display().to_string(),
        work: work.display().to_string(),
    }
}

/// The command `worker-merge` prints and stores for the worker, as it makes it.
fn stored_merge(work: &Path) -> String {
    let tmp = TempDir::new("commands-merge");
    let root = tmp.path().canonicalize().expect("a physical temp path");
    let made = merge_fixture(&root, "feature/issue-1");
    let out = run(
        hook("worker-merge")
            .arg(WORKER)
            .current_dir(&made.main)
            .env("AGENT_WORK", work),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    std::fs::read_to_string(work.join(format!("merge-command.{WORKER}")))
        .expect("the stored merge command")
}

/// Whether the project settings allow `command` by a `Bash(<prefix>*)` rule: Claude Code runs
/// such a call with no permission request, so the PermissionRequest hook never sees it.
fn allowed(command: &str) -> bool {
    let settings: Value = serde_json::from_str(BASE_SETTINGS).expect("project settings");
    settings["permissions"]["allow"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|rule| rule.as_str()?.strip_prefix("Bash(")?.strip_suffix(')'))
        .any(|rule| match rule.strip_suffix('*') {
            Some(prefix) => command.starts_with(prefix),
            None => command == rule,
        })
}

/// What the tooling and the worker prompt hand a worker to run: (row, command, asks). A sandboxed
/// call that Claude Code runs without asking never reaches the PermissionRequest hook, so a row
/// with `asks` false (it runs in the sandbox alone) or one the project settings allow goes
/// through the PreToolUse hooks only.
fn rows(work: &str, merge: String) -> Vec<(&'static str, String, bool)> {
    let body = format!("{work}/handoffs/{WORKER}-pr.md");
    let cargo = "--offline --manifest-path tools/hooks-rs/Cargo.toml";
    vec![
        ("the stored merge command", merge, true),
        (
            "the handoff append",
            format!(
                "echo \"STATUS $(date -u +'%Y-%m-%d %H:%M'): #5 opened; next: wait\" >> {work}/handoffs/2026-01-31-{WORKER}.md"
            ),
            true,
        ),
        ("the push", format!("git push origin {BRANCH}"), true),
        (
            "the PR create",
            format!("gh pr create --draft --title 'fix: x' --body-file {body}"),
            true,
        ),
        (
            "the PR edit",
            format!("gh pr edit 5 --body-file {body}"),
            true,
        ),
        (
            "the PR comment",
            format!("gh pr comment 5 --body-file {body}"),
            true,
        ),
        (
            "the issue comment",
            "gh issue comment 1 -R acme/tool --body 'the lead may merge'".to_owned(),
            true,
        ),
        (
            "the ready check",
            format!("claude-hooks ready-check --body-file {body} --branch {BRANCH}"),
            false,
        ),
        ("the cargo build", format!("cargo build {cargo}"), false),
        (
            "the cargo clippy",
            format!("cargo clippy --all-targets {cargo} -- -D warnings"),
            false,
        ),
        (
            "the cargo test",
            format!("cargo test --test worker_commands {cargo}"),
            false,
        ),
    ]
}

/// The call a worker sends for `command`: its prompt strips a leading `!` and the space after it,
/// so a command that opens with one reaches the hooks as another text (#290).
fn sent(command: &str) -> String {
    match command.strip_prefix('!') {
        Some(rest) => rest.strip_prefix(' ').unwrap_or(rest).to_owned(),
        None => command.to_owned(),
    }
}

/// Why `hook` refused the call, or None when it let it through, and whether it answered `ask`.
fn refusal(
    wiring: &Wiring,
    event: &str,
    hook_command: &str,
    command: &str,
) -> (Option<String>, bool) {
    let payload = json!({
        "hook_event_name": event,
        "cwd": wiring.tree,
        "tool_name": "Bash",
        "tool_input": {"command": command},
    });
    let tree = &wiring.tree;
    let out = run(
        Command::new("sh")
            .args(["-c", hook_command])
            .current_dir(tree)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", "/nonexistent")
            .env("CLAUDE_PROJECT_DIR", tree)
            .env("AGENT_WORKER", WORKER)
            .env("AGENT_LEAD", "lead")
            .env("AGENT_WORK", &wiring.work)
            .env("AGENT_WORKTREE", tree)
            .env("AGENT_GH_REPO", "acme/tool")
            .env(
                "AGENT_APPROVED_PLANS",
                format!("{}/approved-plans", wiring.work),
            ),
        &payload.to_string(),
    );
    let printed: Value = serde_json::from_str(&out.stdout).unwrap_or_default();
    let output = &printed["hookSpecificOutput"];
    // A deny that names a request id leaves the worker waiting on the lead: a command the tooling
    // hands a worker must run with no grant, so it is a refusal too.
    let denied = out.code != 0
        || output["permissionDecision"] == "deny"
        || output["decision"]["behavior"] == "deny";
    let why = denied.then(|| format!("exit {}: {}{}", out.code, out.stdout, out.stderr));
    (why, output["permissionDecision"] == "ask")
}

#[test]
fn no_worker_hook_refuses_a_command_the_tooling_hands_a_worker() {
    let tmp = TempDir::new("commands");
    let wiring = wiring(&tmp);
    // A worker that launches wires at least the secrets guard, the permission hook and the
    // guards plugin's two Bash hooks: an empty list would pass every row.
    assert!(wiring.hooks.len() >= 4, "hooks found: {:?}", wiring.hooks);
    let merge = stored_merge(Path::new(&wiring.work));
    let mut refused = Vec::new();
    for (row, command, asks) in rows(&wiring.work, merge) {
        let command = sent(&command);
        // A PreToolUse `ask` opens the permission request that worker-permission answers, so the
        // PermissionRequest hook sees a call when a hook asked or when no allow rule covers it.
        let mut asked = false;
        for pass in ["PreToolUse", "PermissionRequest"] {
            if pass == "PermissionRequest" && !(asked || (asks && !allowed(&command))) {
                continue;
            }
            for (event, matcher, hook_command) in wiring.hooks.iter().filter(|h| h.0 == pass) {
                let (why, ask) = refusal(&wiring, event, hook_command, &command);
                asked |= ask;
                if let Some(why) = why {
                    refused.push(format!("{row} by {event} {matcher} {hook_command}: {why}"));
                }
            }
        }
    }
    assert!(refused.is_empty(), "refused:\n{}", refused.join("\n"));
}
