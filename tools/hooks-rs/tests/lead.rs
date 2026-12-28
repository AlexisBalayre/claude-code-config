//! `claude-hooks lead` and `claude-hooks workers`, from the main checkout and from a worktree.
mod common;

use common::{executable, git, hook, path_with, run, write, Output, TempDir, TmuxServer};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const BINDINGS: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/workers.tmux.conf"));

/// What a new lead runs on when `project.env` names nothing.
const DEFAULTS: [&str; 4] = ["--model", "sonnet", "--autocompact", "200000"];

/// The settings a lead starts with when the checkout holds none of its own.
fn shipped_settings() -> String {
    let text = include_str!(concat!(env!("WORKER_TEMPLATES"), "/lead-settings.json"));
    serde_json::from_str::<Value>(text).unwrap().to_string()
}

/// `DEFAULTS`, then `rest`.
fn with_defaults(rest: &[&str]) -> Vec<String> {
    [&DEFAULTS[..], rest]
        .concat()
        .iter()
        .map(|arg| arg.to_string())
        .collect()
}

const CLAUDE: &str = r#"#!/bin/sh
{ pwd -P; printf '%s\n' "$PWD"; } > "$FAKE/cwd"
printf '%s\n' "$@" > "$FAKE/claude.args"
printf '%s\n' "${LEAD_SESSION-unset}" > "$FAKE/lead_session"
"#;

// Logs each call with the TMUX and LC_ALL it got. has-session succeeds once new-session ran
// or while $FAKE/session exists.
const TMUX: &str = r#"#!/bin/sh
printf '%s|%s|%s\n' "${TMUX-unset}" "${LC_ALL-unset}" "$*" >> "$FAKE/tmux.log"
shift 2
case $1 in
  has-session) [ -f "$FAKE/session" ] ;;
  new-session) [ -z "${NEW_SESSION_FAIL:-}" ] && : > "$FAKE/session" ;;
  source-file) [ -z "${SOURCE_FAIL:-}" ] ;;
  list-windows) if [ -f "$FAKE/watch-window" ]; then echo watch; fi ;;
  kill-window|new-window) exit 0 ;;
  attach-session|switch-client) exit 0 ;;
  *) exit 1 ;;
esac
"#;

struct Fixture {
    // Held for its Drop, which removes the fixture.
    _tmp: TempDir,
    /// The fixture's physical directory, which also takes the fakes' records.
    root: PathBuf,
    /// The main checkout, with the worktree `.worktrees/issue-1`.
    repo: PathBuf,
    work: PathBuf,
}

impl Fixture {
    fn new(test: &str) -> Fixture {
        Fixture::in_folder(test, "repo")
    }

    /// A fixture whose main checkout is the folder `folder`.
    fn in_folder(test: &str, folder: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("a physical temp path");
        let (repo, work) = (root.join(folder), root.join("work"));
        git(&root, &["init", "-q", "-b", "main", folder]);
        write(&repo.join("sub/f"), "a\n");
        git(&repo, &["add", "sub"]);
        git(&repo, &["commit", "-qm", "a"]);
        let tree = ".worktrees/issue-1";
        git(&repo, &["worktree", "add", "-q", "-b", "b", tree]);
        write(&repo.join(".claude/worker/workers.tmux.conf"), BINDINGS);
        executable(&root.join("bin/claude"), CLAUDE);
        executable(&root.join("bin/tmux"), TMUX);
        Fixture {
            _tmp: tmp,
            root,
            repo,
            work,
        }
    }

    /// The directories a user types the commands in.
    fn starts(&self) -> [PathBuf; 4] {
        ["", "sub", ".worktrees/issue-1", ".worktrees/issue-1/sub"].map(|dir| self.repo.join(dir))
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = hook(args[0]);
        command
            .args(&args[1..])
            .current_dir(dir)
            .env("PWD", dir)
            .env("PATH", path_with(&[&self.root.join("bin")]))
            .env("HOME", self.root.join("home"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .env("AGENT_WORK", &self.work)
            .env("FAKE", &self.root)
            // verify runs these tests from Claude sessions, where `workers` starts no server.
            .env_remove("CLAUDECODE")
            // A lead that runs verify carries its own mark.
            .env_remove("LEAD_SESSION");
        command
    }

    fn run(&self, dir: &Path, args: &[&str]) -> Output {
        run(&mut self.command(dir, args), "")
    }

    fn record(&self, name: &str) -> Vec<String> {
        let text = std::fs::read_to_string(self.root.join(name)).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// The arguments claude got, without the lead's `--settings` pair.
    fn claude_args(&self) -> Vec<String> {
        let mut args = self.record("claude.args");
        if let Some(at) = args.iter().position(|arg| arg == "--settings") {
            assert_eq!(args.drain(at..at + 2).nth(1), Some(shipped_settings()));
        }
        args
    }

    /// Run `lead` from `dir`, which must start claude in the main checkout, and return the
    /// arguments claude got.
    fn lead(&self, dir: &Path, args: &[&str]) -> Vec<String> {
        let _ = std::fs::remove_file(self.root.join("cwd"));
        let out = self.run(dir, &[&["lead"], args].concat());
        assert_eq!(out.code, 0, "{}", out.text());
        let repo = self.repo.display().to_string();
        assert_eq!(
            self.record("cwd"),
            [repo.clone(), repo],
            "from {}",
            dir.display()
        );
        assert_eq!(self.record("lead_session"), ["launch"], "{args:?}");
        assert!(
            self.record("claude.args")
                .contains(&"--settings".to_owned()),
            "{args:?}"
        );
        self.claude_args()
    }

    /// The tmux calls without their socket, which must be the state directory's.
    fn tmux_calls(&self, work: &Path) -> Vec<String> {
        let socket = format!("-S {}/tmux.sock ", work.display());
        self.record("tmux.log")
            .iter()
            .map(|line| {
                assert!(line.contains(&socket), "{line}");
                line.replace(&socket, "")
            })
            .collect()
    }
}

#[test]
fn lead_starts_claude_in_the_main_checkout_from_anywhere_in_it() {
    let fixture = Fixture::new("lead-start");
    for dir in fixture.starts() {
        assert_eq!(
            fixture.lead(&dir, &[]),
            with_defaults(&["--name", "lead-repo", "/guards:lead"])
        );
    }
}

#[test]
fn lead_is_named_for_the_checkout_folder_and_prints_the_name() {
    let fixture = Fixture::in_folder("lead-name", "my repo+x");
    let out = fixture.run(&fixture.repo, &["lead"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        fixture.claude_args(),
        with_defaults(&["--name", "lead-my-repo-x", "/guards:lead"])
    );
    assert!(
        out.text().contains("AGENT_LEAD=lead-my-repo-x"),
        "{}",
        out.text()
    );
}

#[test]
fn lead_keeps_dots_underscores_and_dashes_of_the_folder_name() {
    let fixture = Fixture::in_folder("lead-name-keep", "my.repo_x-1");
    assert_eq!(
        fixture.lead(&fixture.repo, &[]),
        with_defaults(&["--name", "lead-my.repo_x-1", "/guards:lead"])
    );
}

#[test]
fn lead_continue_passes_no_name_and_says_the_resumed_session_keeps_its_own() {
    let fixture = Fixture::new("lead-continue-print");
    let out = fixture.run(&fixture.repo, &["lead", "--continue"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.claude_args(), ["--continue"]);
    assert!(!out.text().contains("AGENT_LEAD="), "{}", out.text());
    assert!(
        out.text().contains(
            "resuming the last session, which keeps its own name (a new lead is named lead-repo)"
        ),
        "{}",
        out.text()
    );
}

#[test]
fn lead_starts_from_the_handoff_of_the_state_directory() {
    let fixture = Fixture::new("lead-handoff");
    let handoff = fixture.work.join("lead-handoff.md");
    write(&handoff, "in flight\n");
    let prompt = format!(
        "/guards:lead Read {} and continue the work it hands off.",
        handoff.display()
    );
    for dir in fixture.starts() {
        assert_eq!(
            fixture.lead(&dir, &["--model", "opus"]),
            [
                "--autocompact",
                "200000",
                "--name",
                "lead-repo",
                &prompt,
                "--model",
                "opus"
            ]
        );
    }
}

#[test]
fn lead_takes_its_model_and_window_from_the_main_checkouts_project_env() {
    let fixture = Fixture::new("lead-models");
    write(
        &fixture.repo.join(".claude/project.env"),
        "LEAD_MODEL=opus\nLEAD_AUTOCOMPACT=150000\n",
    );
    for dir in fixture.starts() {
        assert_eq!(
            fixture.lead(&dir, &[]),
            [
                "--model",
                "opus",
                "--autocompact",
                "150000",
                "--name",
                "lead-repo",
                "/guards:lead"
            ]
        );
    }
}

#[test]
fn lead_given_a_window_still_adds_its_model() {
    let fixture = Fixture::new("lead-passed-window");
    assert_eq!(
        fixture.lead(&fixture.repo, &["--autocompact=auto"]),
        [
            "--model",
            "sonnet",
            "--name",
            "lead-repo",
            "/guards:lead",
            "--autocompact=auto"
        ]
    );
}

#[test]
fn lead_reads_no_handoff_from_an_empty_file_or_the_handoffs_directory() {
    let fixture = Fixture::new("lead-empty");
    write(&fixture.work.join("lead-handoff.md"), "");
    write(&fixture.work.join("handoffs/lead-handoff.md"), "planted\n");
    assert_eq!(
        fixture.lead(&fixture.repo, &[]),
        with_defaults(&["--name", "lead-repo", "/guards:lead"])
    );
}

#[test]
fn with_no_agent_work_the_handoff_sits_under_home_named_for_the_main_checkout() {
    let fixture = Fixture::new("lead-home");
    let handoff = fixture.root.join("home/.agent-work/repo/lead-handoff.md");
    write(&handoff, "in flight\n");
    for dir in fixture.starts() {
        for unset in [true, false] {
            let mut command = fixture.command(&dir, &["lead"]);
            if unset {
                command.env_remove("AGENT_WORK");
            } else {
                command.env("AGENT_WORK", "");
            }
            let out = run(&mut command, "");
            assert_eq!(out.code, 0, "{}", out.text());
            let args = fixture.record("claude.args");
            assert!(
                args.last()
                    .is_some_and(|prompt| prompt.contains(&handoff.display().to_string())),
                "{args:?}"
            );
        }
    }
}

#[test]
fn lead_continue_resumes_the_main_checkouts_session() {
    let fixture = Fixture::new("lead-continue");
    write(&fixture.work.join("lead-handoff.md"), "in flight\n");
    for dir in fixture.starts() {
        for flag in ["--continue", "-c"] {
            assert_eq!(
                fixture.lead(&dir, &[flag, "--model", "opus"]),
                ["--continue", "--model", "opus"]
            );
        }
    }
}

#[test]
fn a_leads_settings_keep_what_the_lead_uses() {
    let settings: Value = serde_json::from_str(&shipped_settings()).unwrap();
    let denied = settings["permissions"]["deny"].as_array().unwrap();
    // Read when the test runs: a change under `plugins/guards/` already runs the crate's gates.
    let skill = Path::new(env!("WORKER_TEMPLATES")).join("../skills/lead");
    let read = |file: &str| std::fs::read_to_string(skill.join(file)).expect(file);
    let (guide, writes) = (read("SKILL.md"), read("PROTECTED-WRITES.md"));
    for rule in denied {
        let rule = rule.as_str().unwrap();
        assert!(!guide.contains(rule) && !writes.contains(rule), "{rule}");
    }
    let tools = "Agent AskUserQuestion Bash Edit ListAgents Monitor Read ReportFindings \
                 SendMessage Skill TaskStop ToolSearch WebSearch Write Agent(Plan) \
                 Agent(general-purpose) Agent(claude-code-guide) Agent(web-fetch)";
    for kept in tools.split_whitespace() {
        assert!(!denied.iter().any(|rule| rule == kept), "{kept} is denied");
    }
    for kept in [
        "claude-in-chrome",
        "core:file-ticket",
        "core:pr-description",
        "doctor",
        "guards:lead",
        "mattpocock-skills:code-review",
        "simplify",
    ] {
        assert!(settings["skillOverrides"][kept].is_null(), "{kept} is off");
    }
}

#[test]
fn lead_starts_no_claude_on_a_settings_key_it_does_not_use() {
    let fixture = Fixture::new("lead-settings-refused");
    let own = fixture.repo.join(".claude/worker/lead-settings.json");
    for text in [
        "{\"hooks\": {}}",
        "{\"permissions\": {\"deny\": [], \"allow\": []}}",
        "{\"permissions\": []}",
        "{\"permissions\": {\"defaultMode\": \"bypassPermissions\"}}",
        "{\"env\": {}}",
        "not JSON",
    ] {
        write(&own, text);
        let out = fixture.run(&fixture.repo, &["lead"]);
        assert_eq!(out.code, 2, "{text}: {}", out.text());
        assert!(out.stderr.contains("lead-settings.json"), "{}", out.stderr);
    }
    assert!(fixture.record("claude.args").is_empty());
    // The user's own settings replace the lead's, which are then not read.
    let out = fixture.run(&fixture.repo, &["lead", "--continue", "--settings={}"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        fixture.record("claude.args"),
        ["--continue", "--settings={}"]
    );
}

#[test]
fn lead_loads_the_main_checkouts_board_mod() {
    let fixture = Fixture::new("lead-mod");
    let board = fixture.repo.join("plugins/lead-board");
    write(&board.join(".claude-plugin/plugin.json"), "{}\n");
    let flag = ["--plugin-dir".to_owned(), board.display().to_string()];
    for dir in fixture.starts() {
        assert_eq!(
            fixture.lead(&dir, &[]),
            [
                &flag[..],
                &with_defaults(&["--name", "lead-repo", "/guards:lead"])
            ]
            .concat()
        );
        assert_eq!(
            fixture.lead(&dir, &["--continue"]),
            [&flag[..], &["--continue".to_owned()]].concat()
        );
    }
}

#[test]
fn lead_loads_the_guards_plugin_that_holds_its_command() {
    let fixture = Fixture::new("lead-guards");
    let vendored = fixture
        .repo
        .join("vendor/claude-code-config/plugins/guards");
    let own = fixture.repo.join("plugins/guards");
    for guards in [&vendored, &own] {
        write(&guards.join(".claude-plugin/plugin.json"), "{}\n");
        assert_eq!(
            fixture.lead(&fixture.repo, &["--continue"]),
            ["--plugin-dir", &guards.display().to_string(), "--continue"]
        );
    }
}

#[test]
fn lead_loads_the_vendored_board_mod_unless_the_checkout_has_its_own() {
    let fixture = Fixture::new("lead-vendored-mod");
    let vendored = fixture
        .repo
        .join("vendor/claude-code-config/plugins/lead-board");
    let own = fixture.repo.join("plugins/lead-board");
    for board in [&vendored, &own] {
        write(&board.join(".claude-plugin/plugin.json"), "{}\n");
        assert_eq!(
            fixture.lead(&fixture.repo, &["--continue"]),
            ["--plugin-dir", &board.display().to_string(), "--continue"]
        );
    }
}

#[test]
fn lead_passes_over_a_board_folder_with_no_manifest() {
    let fixture = Fixture::new("lead-bare-mod");
    let vendored = fixture
        .repo
        .join("vendor/claude-code-config/plugins/lead-board");
    write(&vendored.join(".claude-plugin/plugin.json"), "{}\n");
    write(
        &fixture
            .repo
            .join("plugins/lead-board/.claude-plugin/types/tsconfig.json"),
        "{}\n",
    );
    assert_eq!(
        fixture.lead(&fixture.repo, &["--continue"]),
        [
            "--plugin-dir",
            &vendored.display().to_string(),
            "--continue"
        ]
    );
}

/// The session's own plugin named `name` under the config directory `config`.
fn dev_mod(config: &Path, session: &str, name: &str) -> PathBuf {
    let folder = config.join("dev-mods").join(session).join("a-mod");
    write(
        &folder.join(".claude-plugin/plugin.json"),
        &format!("{{\"name\": \"{name}\"}}\n"),
    );
    folder
}

#[test]
fn lead_continue_refuses_a_sessions_own_copy_of_the_board_mod() {
    let fixture = Fixture::new("lead-dev-mod");
    let config = fixture.root.join("home/.claude");
    let copies = ["a-session", "another"].map(|session| dev_mod(&config, session, "lead-board"));
    for flag in ["--continue", "-c"] {
        let out = fixture.run(&fixture.repo, &["lead", flag]);
        assert_eq!(out.code, 2, "{}", out.text());
        for copy in &copies {
            assert!(
                out.stderr.contains(&copy.display().to_string()),
                "{}",
                out.stderr
            );
        }
        assert!(out.stderr.contains("plain `lead`"), "{}", out.stderr);
    }
    assert!(fixture.record("claude.args").is_empty());
    assert_eq!(
        fixture.lead(&fixture.repo, &[]),
        with_defaults(&["--name", "lead-repo", "/guards:lead"])
    );
}

#[test]
fn lead_continue_runs_beside_a_dev_mod_of_another_name() {
    let fixture = Fixture::new("lead-dev-mod-other");
    dev_mod(&fixture.root.join("home/.claude"), "a-session", "other");
    assert_eq!(fixture.lead(&fixture.repo, &["--continue"]), ["--continue"]);
}

#[test]
fn lead_continue_looks_for_dev_mods_in_claude_config_dir() {
    let fixture = Fixture::new("lead-dev-mod-config");
    let config = fixture.root.join("config");
    let copy = dev_mod(&config, "a-session", "lead-board");
    let mut command = fixture.command(&fixture.repo, &["lead", "--continue"]);
    command.env("CLAUDE_CONFIG_DIR", &config);
    let out = run(&mut command, "");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(
        out.stderr.contains(&copy.display().to_string()),
        "{}",
        out.stderr
    );
    assert!(fixture.record("claude.args").is_empty());
}

#[test]
fn a_worktrees_git_files_do_not_move_where_lead_starts() {
    let fixture = Fixture::new("lead-planted");
    git(&fixture.root, &["init", "-q", "-b", "main", "planted"]);
    let tree = fixture.repo.join(".worktrees/issue-1");
    let planted = fixture.root.join("planted/.git");
    write(
        &tree.join(".git"),
        &format!("gitdir: {}\n", planted.display()),
    );
    let handoff = fixture.root.join("home/.agent-work/repo/lead-handoff.md");
    write(&handoff, "in flight\n");
    let mut command = fixture.command(&tree, &["lead"]);
    command.env_remove("AGENT_WORK");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.record("cwd")[0], fixture.repo.display().to_string());
    let args = fixture.record("claude.args");
    assert!(
        args.last()
            .is_some_and(|prompt| prompt.contains(&handoff.display().to_string())),
        "{args:?}"
    );
}

#[test]
fn neither_command_starts_where_git_could_read_another_repository() {
    let fixture = Fixture::new("lead-refuse");
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).expect("a directory outside");
    let commondir = fixture.repo.join(".git/commondir");
    for command in ["lead", "workers"] {
        let out = fixture.run(&outside, &[command]);
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(out.stderr.contains("main checkout"), "{}", out.stderr);
        write(&commondir, "../elsewhere\n");
        let out = fixture.run(&fixture.repo, &[command]);
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(out.stderr.contains("commondir"), "{}", out.stderr);
        std::fs::remove_file(&commondir).expect("remove commondir");
    }
    assert!(fixture.record("cwd").is_empty());
    assert!(fixture.record("tmux.log").is_empty());
}

#[test]
fn workers_creates_the_session_with_the_templates_look_then_attaches() {
    let fixture = Fixture::new("workers-create");
    let (repo, work) = (&fixture.repo, &fixture.work);
    let filled = work.join("launch/workers.tmux.conf");
    for dir in fixture.starts() {
        let _ = std::fs::remove_dir_all(work);
        let _ = std::fs::remove_file(fixture.root.join("session"));
        let _ = std::fs::remove_file(fixture.root.join("tmux.log"));
        let mut command = fixture.command(&dir, &["workers"]);
        // Inside another server's pane.
        command.env("TMUX", "/elsewhere,1,0");
        let out = run(&mut command, "");
        assert_eq!(out.code, 0, "{}", out.text());
        assert_eq!(
            fixture.tmux_calls(work),
            [
                "unset|unset|has-session -t =workers".to_owned(),
                format!(
                    "unset|unset|new-session -d -s workers -c {}",
                    repo.display()
                ),
                format!("unset|unset|source-file {}", filled.display()),
                "unset|unset|list-windows -t =workers -F #W".to_owned(),
                format!(
                    "unset|unset|new-window -d -t =workers: -n watch -c {} env AGENT_WORK={} WATCH_SECS=60 {} watch",
                    repo.display(),
                    work.display(),
                    Path::new(env!("CARGO_BIN_EXE_claude-hooks"))
                        .canonicalize()
                        .expect("the binary")
                        .display()
                ),
                "unset|C.UTF-8|attach-session -t =workers".to_owned(),
            ]
        );
        let conf = std::fs::read_to_string(&filled).expect("the filled template");
        let exe = Path::new(env!("CARGO_BIN_EXE_claude-hooks"))
            .canonicalize()
            .expect("the binary");
        assert!(conf.contains(&format!("'{}' worker-tmux menu", exe.display())));
        assert!(conf.contains(&format!("AGENT_WORK='{}'", work.display())));
        assert!(!conf.contains("@CLAUDE_HOOKS@") && !conf.contains("@AGENT_WORK@"));
    }
}

/// Open session with a window named `watch`, and a beat `age` seconds old.
fn with_watch_window(test: &str, age: u64) -> (Fixture, Vec<String>) {
    let fixture = Fixture::new(test);
    write(&fixture.root.join("session"), "");
    write(&fixture.root.join("watch-window"), "");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    write(
        &fixture.work.join("logs/watch.beat"),
        &format!("{}\n", now - age),
    );
    let out = fixture.run(&fixture.repo, &["workers"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let calls = fixture.tmux_calls(&fixture.work);
    (fixture, calls)
}

#[test]
fn workers_keeps_a_watch_window_that_is_beating() {
    let (_fixture, calls) = with_watch_window("workers-keep-watch", 10);
    assert_eq!(
        calls,
        [
            "unset|unset|has-session -t =workers",
            "unset|unset|list-windows -t =workers -F #W",
            "unset|C.UTF-8|attach-session -t =workers",
        ]
    );
}

#[test]
fn workers_replaces_a_watch_window_that_stopped_beating() {
    let (_fixture, calls) = with_watch_window("workers-replace-watch", 1000);
    assert_eq!(calls.len(), 5, "{calls:?}");
    assert_eq!(calls[1], "unset|unset|list-windows -t =workers -F #W");
    assert_eq!(calls[2], "unset|unset|kill-window -t =workers:=watch");
    assert!(
        calls[3].contains("new-window -d -t =workers: -n watch")
            && calls[3].contains("WATCH_SECS=60 "),
        "{calls:?}"
    );
}

#[test]
fn workers_hands_the_window_the_cycle_from_project_env() {
    let fixture = Fixture::new("workers-secs");
    write(
        &fixture.repo.join(".claude/project.env"),
        "WATCH_SECS=1000\n",
    );
    let out = fixture.run(&fixture.repo, &["workers"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let calls = fixture.tmux_calls(&fixture.work);
    assert!(
        calls
            .iter()
            .any(|call| call.contains("new-window") && call.contains("WATCH_SECS=1000 ")),
        "{calls:?}"
    );
}

#[test]
fn workers_only_attaches_to_a_session_that_is_open() {
    let fixture = Fixture::new("workers-attach");
    write(&fixture.root.join("session"), "");
    let out = fixture.run(&fixture.repo.join(".worktrees/issue-1"), &["workers"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let calls = fixture.tmux_calls(&fixture.work);
    assert_eq!(calls[0], "unset|unset|has-session -t =workers");
    assert_eq!(calls[1], "unset|unset|list-windows -t =workers -F #W");
    assert!(
        calls[2].contains("new-window -d -t =workers: -n watch"),
        "{calls:?}"
    );
    assert_eq!(calls[3], "unset|C.UTF-8|attach-session -t =workers");
    assert_eq!(calls.len(), 4, "{calls:?}");
}

#[test]
fn workers_switches_the_client_inside_its_own_server() {
    let fixture = Fixture::new("workers-switch");
    write(&fixture.root.join("session"), "");
    let socket = fixture.work.join("tmux.sock");
    write(&socket, "");
    let own = format!("{},1,0", socket.display());
    let mut command = fixture.command(&fixture.repo, &["workers"]);
    command.env("TMUX", &own);
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        fixture.tmux_calls(&fixture.work).last(),
        Some(&format!("{own}|C.UTF-8|switch-client -t =workers"))
    );
}

#[test]
fn workers_attaches_with_a_warning_when_the_template_does_not_load() {
    let fixture = Fixture::new("workers-unloaded");
    let mut command = fixture.command(&fixture.repo, &["workers"]);
    command.env("SOURCE_FAIL", "1");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stderr.contains("key bindings"), "{}", out.stderr);
    let calls = fixture.tmux_calls(&fixture.work);
    assert!(calls
        .last()
        .is_some_and(|call| call.contains("attach-session")));
}

#[test]
fn workers_attaches_to_nothing_when_tmux_starts_no_session() {
    let fixture = Fixture::new("workers-failed");
    let mut command = fixture.command(&fixture.repo, &["workers"]);
    command.env("NEW_SESSION_FAIL", "1");
    let out = run(&mut command, "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(fixture.tmux_calls(&fixture.work).len(), 2);
}

#[test]
fn workers_starts_no_server_inside_a_claude_session() {
    let fixture = Fixture::new("workers-nested");
    let mut command = fixture.command(&fixture.repo, &["workers"]);
    command.env("CLAUDECODE", "1");
    let out = run(&mut command, "");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(
        out.stderr.contains("outside any Claude session"),
        "{}",
        out.stderr
    );
    assert_eq!(
        fixture.tmux_calls(&fixture.work),
        ["unset|unset|has-session -t =workers"]
    );
}

#[test]
fn workers_takes_no_argument() {
    let fixture = Fixture::new("workers-usage");
    let out = fixture.run(&fixture.repo, &["workers", "--continue"]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(fixture.record("tmux.log").is_empty());
}

#[test]
fn a_real_server_gets_the_look_before_any_launch() {
    let fixture = Fixture::new("workers-real");
    // A short name: a unix socket's path holds about 100 bytes.
    let socket = fixture.work.join("tmux.sock");
    std::fs::create_dir_all(&fixture.work).expect("create the state directory");
    let path = std::env::var_os("PATH").unwrap_or_default();
    // The server's own session stands in for one an earlier run left, under another name.
    let Some(server) = TmuxServer::start(&socket, &path) else {
        return;
    };
    server.tmux(&["rename-session", "-t", "=workers", "other"]);
    // With no terminal the attach fails, after the session exists and holds the template.
    let mut command = fixture.command(&fixture.repo, &["workers"]);
    command.env("PATH", &path);
    run(&mut command, "");
    server.tmux(&["has-session", "-t", "=workers"]);
    assert_eq!(
        server.tmux(&["show-options", "-gv", "status-left-length"]),
        "20"
    );
    // The whole table: not every tmux narrows it to a key named after it.
    let keys = server.tmux(&["list-keys", "-T", "prefix"]);
    let bound = keys.lines().any(|line| {
        line.split_whitespace().nth(3) == Some("j") && line.contains("worker-tmux menu")
    });
    assert!(bound, "{keys}");
}
