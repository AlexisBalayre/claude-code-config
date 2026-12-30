mod common;

use common::{
    age, executable, git, git_stdout, hook, path_with, run, sandbox_refuses, wait_for_line, write,
    Lead, Output, Refused, TempDir, TmuxServer,
};
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const BINDINGS: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/workers.tmux.conf"));
const SETTINGS: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/worker-settings.json"));
const PROMPT: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/worker-prompt.md"));
// On one line: tests/verify.rs finds a template include by its `concat!(env!(` prefix.
#[rustfmt::skip]
const SKILL: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/../skills/lead/SKILL.md"));
// A name holding each kind of character the launcher takes.
const LEAD: &str = "Repo.lead_2-x";

// Logs each call. list-windows prints $FAKE/windows and list-panes $FAKE/panes, new-window runs
// its command, up to the chained one after a lone ';', in its -c directory as the server would,
// adds a live worker pane to $FAKE/panes and prints the pane id %7, set-option succeeds,
// source-file does unless SOURCE_FAIL is set, and display-message shows a live pane. A failing
// new-window prints a pane id too, so only its exit status tells the launch it failed.
const TMUX: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE/tmux.log"
shift 2
case $1 in
  list-windows) [ -z "${TMUX_NO_SESSION:-}" ] || exit 1; cat "$FAKE/windows" 2>/dev/null; exit 0 ;;
  list-panes) [ -z "${TMUX_NO_SESSION:-}" ] || exit 1; cat "$FAKE/panes" 2>/dev/null; exit 0 ;;
  new-window) [ -z "${NEW_WINDOW_FAIL:-}" ] || { echo %7; exit 1; }
    while [ "$1" != -- ]; do [ "$1" = -c ] && { cd "$2" || exit 1; }; shift; done; shift
    seen=; for a; do shift; [ "$a" = ";" ] && seen=1; [ -n "$seen" ] || set -- "$@" "$a"; done
    "$@" > /dev/null; echo '%7 %7 0' >> "$FAKE/panes"; echo %7 ;;
  set-option) case "$*" in *@worker_pane*) [ -z "${SET_FAIL:-}" ] ;; esac ;;
  display-message) echo "${PANE_DEAD:-0}" ;;
  source-file) [ -z "${SOURCE_FAIL:-}" ] ;;
  *) exit 1 ;;
esac
"#;

// Logs each call and answers the issue's title read with $FAKE/title.json, failing without one.
const GH: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE/gh.log"
printf '%s\n' "$GIT_DIR" "$GIT_COMMON_DIR" "$GIT_WORK_TREE" > "$FAKE/gh.env"
cat "$FAKE/title.json"
"#;

// GitHub's two answers to the App, or $FAKE/curl.answer in place of both.
const CURL: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE/curl.args"
request=$(cat)
printf '%s\n' "$request" >> "$FAKE/curl.stdin"
[ ! -f "$FAKE/curl.answer" ] || { cat "$FAKE/curl.answer"; exit; }
case $request in
  *access_tokens*) echo '{"token":"ghs_fake-bot-token"}' ;;
  *) echo '{"id":42}' ;;
esac
"#;

const CLAUDE: &str = r#"#!/bin/sh
if [ "$1" = plugin ]; then cat "$FAKE/plugins.json" 2>/dev/null || echo '[]'; exit; fi
pwd -P > "$FAKE/cwd"
printf '%s\n' "$AGENT_WORKER" "$AGENT_WORK" "$AGENT_GH_REPO" "$AGENT_APPROVED_PLANS" "$AGENT_WORKTREE" "$AGENT_LEAD" > "$FAKE/env"
printf '%s\n' "$@" > "$FAKE/claude.args"
echo "$AGENT_WORKER" >> "$FAKE/started"
"#;

struct Fixture {
    // Held for its Drop, which removes the fixture.
    _tmp: TempDir,
    /// The fixture's physical directory, which also takes the fakes' records.
    root: PathBuf,
    /// The main checkout.
    repo: PathBuf,
    work: PathBuf,
}

impl Fixture {
    /// Build a main checkout with a bare origin, the worker templates, and a fake tmux and claude.
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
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
        // Fetches keep reading the bare repository: only the push URL names a host.
        let hosted = "git@host.example:acme/tool.git";
        git(&repo, &["remote", "set-url", "--push", "origin", hosted]);
        write(&repo.join(".claude/worker/worker-settings.json"), SETTINGS);
        write(&repo.join(".claude/worker/worker-prompt.md"), PROMPT);
        write(&repo.join(".claude/worker/workers.tmux.conf"), BINDINGS);
        executable(&root.join("bin/tmux"), TMUX);
        executable(&root.join("bin/claude"), CLAUDE);
        // In stay too, the one directory of fakes a real server's tests put on PATH.
        executable(&root.join("bin/gh"), GH);
        executable(&root.join("stay/gh"), GH);
        // In every fixture, so no launch can reach GitHub.
        executable(&root.join("bin/curl"), CURL);
        write(&root.join("title.json"), r#"{"title":"Fix the thing;"}"#);
        std::fs::create_dir_all(repo.join(".claude/bin")).expect("create bin");
        std::fs::copy(
            env!("CARGO_BIN_EXE_claude-hooks"),
            repo.join(".claude/bin/claude-hooks"),
        )
        .expect("copy the binary");
        Fixture {
            _tmp: tmp,
            root,
            repo,
            work,
        }
    }

    /// Add the worktree `.worktrees/<dir>` on the branch `b-<dir>`.
    fn worktree(&self, dir: &str) {
        let (branch, path) = (format!("b-{dir}"), format!(".worktrees/{dir}"));
        git(&self.repo, &["worktree", "add", "-q", "-b", &branch, &path]);
        let copy = self.repo.join(path).join(".claude/bin/claude-hooks");
        std::fs::create_dir_all(copy.parent().expect("a bin directory")).expect("create bin");
        std::fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), copy).expect("copy the binary");
    }

    fn tree(&self, dir: &str) -> String {
        format!("{}/.worktrees/{dir}", self.repo.display())
    }

    fn project_env(&self, text: &str) {
        write(&self.repo.join(".claude/project.env"), text);
    }

    fn command(&self, args: &[&str]) -> Command {
        self.verb("worker-launch", args)
    }

    fn verb(&self, verb: &str, args: &[&str]) -> Command {
        let mut command = hook(verb);
        command
            .args(args)
            .current_dir(&self.repo)
            .env("PATH", path_with(&[&self.root.join("bin")]))
            .env("HOME", self.root.join("home"))
            .env("AGENT_WORK", &self.work)
            .env("AGENT_LEAD", LEAD)
            .env("FAKE", &self.root);
        // The user's own shell may set one.
        for (variable, _) in MOVED {
            command.env_remove(variable);
        }
        // Or the launch reads the user's real settings in place of the fixture's.
        command.env_remove("CLAUDE_CONFIG_DIR");
        command
    }

    fn launch(&self, args: &[&str]) -> Output {
        run(&mut self.command(args), "")
    }

    /// Launch a worker that must start, and return the settings file claude was handed.
    fn settings(&self, args: &[&str]) -> Value {
        let out = self.launch(args);
        assert_eq!(out.code, 0, "{}", out.text());
        let file = self.work.join(format!("launch/{}.settings.json", args[0]));
        serde_json::from_str(&self.record(&file)).expect("the settings file is JSON")
    }

    fn tick(&self) -> Output {
        run(&mut self.verb("launch-tick", &[]), "")
    }

    /// Set the cap and how many workers the fake tmux shows running.
    fn capped(&self, cap: usize, running: usize) {
        self.project_env(&format!("WORKER_CAP={cap}\n"));
        let panes = (1..=running).fold(String::new(), |panes, n| panes + &format!("%{n} %{n} 0\n"));
        write(&self.root.join("panes"), &panes);
    }

    /// Take the queue's lock, as another launch would, until the file is dropped.
    fn hold_queue_lock(&self) -> File {
        std::fs::create_dir_all(self.work.join("launch")).expect("create the launch directory");
        let lock = File::create(self.work.join("launch/queue.lock")).expect("open the lock");
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
        lock
    }

    fn enqueue(&self, lines: &str) {
        write(&self.work.join("launch/queue.txt"), lines);
    }

    fn queue(&self) -> String {
        self.record(&self.work.join("launch/queue.txt"))
    }

    /// The workers the fake claude ran as, in order.
    fn started(&self) -> Vec<String> {
        let started = self.record(&self.root.join("started"));
        started.lines().map(str::to_owned).collect()
    }

    fn record(&self, file: &Path) -> String {
        std::fs::read_to_string(file).unwrap_or_default()
    }

    /// The directory the fake claude started in, empty when it never ran.
    fn started_in(&self) -> String {
        self.record(&self.root.join("cwd")).trim_end().to_owned()
    }

    fn tmux_log(&self) -> Vec<String> {
        let log = self.record(&self.root.join("tmux.log"));
        log.lines().map(str::to_owned).collect()
    }

    fn claude_args(&self) -> Vec<String> {
        let args = self.record(&self.root.join("claude.args"));
        args.lines().map(str::to_owned).collect()
    }

    fn socket(&self) -> String {
        self.work.join("tmux.sock").display().to_string()
    }

    /// The files of the worktree admin dir `.git/worktrees/<id>` that git follows to a
    /// repository or a worktree.
    fn admin_files(&self, id: &str) -> [String; 2] {
        ["commondir", "gitdir"].map(|file| format!("{}/{file}", self.admin_dir(id)))
    }

    fn admin_dir(&self, id: &str) -> String {
        format!("{}/.git/worktrees/{id}", self.repo.display())
    }

    /// The guarded paths a launch into `.worktrees/<dir>` denies: what git reads under `.git`,
    /// the lead's state, the worktree's own `.claude`, and the binary.
    fn guarded(&self, dir: &str) -> Vec<String> {
        let (repo, work) = (self.repo.display(), self.work.display());
        let claude = format!("{}/.claude", self.tree(dir));
        let git = ["hooks", "config", "info"].map(|entry| format!("{repo}/.git/{entry}"));
        let state = [
            "lead-handoff.md",
            "requests",
            "grants",
            "grants.log",
            "approved-plans",
            "lead-inbox.txt",
            "lead-inbox.read",
            "tmux.sock",
            "launch",
            "store.git",
            "verify",
            "verify-queue",
            "stamps",
            "deps-stamp",
            "deps-stamp.new",
            "logs",
            "board-seen.txt",
            "watch.lock",
            "private",
            "user-actions.md",
            "merge-command.w5-1",
            "merge-conflict.w5-1",
        ]
        .map(|entry| format!("{work}/{entry}"));
        let main = cfg!(target_os = "macos").then(|| format!("{repo}/.git/commondir"));
        git.into_iter()
            .chain(main)
            .chain(self.admin_files(dir))
            .chain(state)
            .chain([format!("{}/.git", self.tree(dir)), claude, exe()])
            .collect()
    }
}

/// The path of the binary under test, as the launcher writes it into the profile.
fn exe() -> String {
    Path::new(env!("CARGO_BIN_EXE_claude-hooks"))
        .canonicalize()
        .expect("the built binary")
        .display()
        .to_string()
}

fn strings(list: &Value) -> Vec<String> {
    let list = list.as_array().expect("a JSON array");
    let mut strings: Vec<String> = list
        .iter()
        .map(|item| item.as_str().expect("a string").to_owned())
        .collect();
    strings.sort();
    strings
}

fn sorted(mut list: Vec<String>) -> Vec<String> {
    list.sort();
    list
}

/// What every worker is denied reading: the credential stores, the hidden names in the other
/// checkouts, the lead's private directory and the launch files.
fn credentials(fixture: &Fixture) -> Vec<String> {
    let mut list = CREDENTIALS.map(str::to_owned).to_vec();
    list.push(format!("{}/private", fixture.work.display()));
    list.push(format!("{}/launch", fixture.work.display()));
    list.extend(in_every_checkout(fixture));
    list
}

/// The hidden names at the top of the main checkout and of every worktree of it. No `**` under
/// the checkout: it would reach into `.git/`, where `worker-merge` reads refs.
fn in_every_checkout(fixture: &Fixture) -> Vec<String> {
    let repo = fixture.repo.display();
    let mut list = Vec::new();
    for name in &CREDENTIALS[..HIDDEN] {
        let name = name.strip_prefix("**/").unwrap_or(name);
        list.push(format!("{repo}/{name}"));
        list.push(format!("{repo}/.worktrees/*/{name}"));
    }
    list
}

fn refused(fixture: &Fixture, out: &Output) {
    assert_eq!(out.code, 2, "{}", out.text());
    assert_eq!(fixture.started_in(), "", "claude started");
}

#[test]
fn a_relaunch_starts_in_the_issues_existing_worktree() {
    let fixture = Fixture::new("relaunch");
    fixture.worktree("issue-1-own");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.started_in(), fixture.tree("issue-1-own"));
}

/// Whether `copy` is an executable copy of the launcher, with nothing left beside it.
fn assert_refreshed(copy: &Path) {
    let read = |path: &Path| std::fs::read(path).expect("read a binary");
    assert!(
        read(copy) == read(Path::new(env!("CARGO_BIN_EXE_claude-hooks"))),
        "{} is not the launcher",
        copy.display()
    );
    let mode = copy.metadata().expect("stat the copy").permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert!(!copy.with_file_name("claude-hooks.new").exists());
}

#[test]
fn a_relaunch_refreshes_a_binary_that_is_not_the_launchers() {
    let fixture = Fixture::new("stale-binary");
    fixture.worktree("issue-1-own");
    let copy = PathBuf::from(fixture.tree("issue-1-own")).join(".claude/bin/claude-hooks");
    executable(&copy, "#!/bin/sh\n");
    // Held open, so the new file cannot take the old one's inode number.
    let old = File::open(&copy).expect("open the old copy");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stderr.contains("refreshed"), "{}", out.stderr);
    assert_eq!(fixture.started_in(), fixture.tree("issue-1-own"));
    assert_refreshed(&copy);
    let inode = |found: std::io::Result<std::fs::Metadata>| found.expect("stat a copy").ino();
    assert_ne!(
        inode(copy.metadata()),
        inode(old.metadata()),
        "rewritten in place"
    );
}

/// Launch `w5-1` and wait for it with a limit: a launch that reads a pipe never ends. Returns its
/// exit code and what it printed.
fn launch_within_a_minute(fixture: &Fixture) -> (Option<i32>, String) {
    let mut launch = fixture
        .command(&["w5-1"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the launch");
    let limit = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = launch.try_wait().expect("wait for the launch") {
            break status;
        }
        if Instant::now() > limit {
            launch.kill().expect("kill the launch");
            panic!("the launch read the pipe");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut stderr = String::new();
    launch
        .stderr
        .take()
        .expect("the piped stderr")
        .read_to_string(&mut stderr)
        .expect("read what the launch printed");
    (status.code(), stderr)
}

fn make_pipe(fixture: &Fixture) -> PathBuf {
    let pipe = fixture.root.join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status();
    assert!(made.expect("run mkfifo").success());
    pipe
}

#[test]
fn a_refresh_refuses_a_link_to_a_pipe_without_reading_it() {
    let fixture = Fixture::new("link-pipe");
    fixture.worktree("issue-1-own");
    let copy = PathBuf::from(fixture.tree("issue-1-own")).join(".claude/bin/claude-hooks");
    let pipe = make_pipe(&fixture);
    std::fs::remove_file(&copy).expect("make room");
    symlink(&pipe, &copy).expect("plant the link");
    let (code, _) = launch_within_a_minute(&fixture);
    assert_eq!(code, Some(2));
    assert_eq!(fixture.started_in(), "", "claude started");
}

#[test]
fn a_refresh_refuses_a_pipe_in_place_of_the_binary_without_reading_it() {
    let fixture = Fixture::new("fifo-binary");
    fixture.worktree("issue-1-own");
    let copy = PathBuf::from(fixture.tree("issue-1-own")).join(".claude/bin/claude-hooks");
    std::fs::remove_file(&copy).expect("make room");
    let made = Command::new("mkfifo").arg(&copy).status();
    assert!(made.expect("run mkfifo").success());
    let (code, _) = launch_within_a_minute(&fixture);
    assert_eq!(code, Some(2));
    assert_eq!(fixture.started_in(), "", "claude started");
}

#[test]
fn a_relaunch_refuses_settings_that_are_not_a_regular_file_without_reading_them() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    type Plant = fn(&Fixture, &Path);
    let cases: [(&str, Plant); 7] = [
        ("link-pipe", |fixture, file| {
            symlink(make_pipe(fixture), file).expect("plant the link to a pipe")
        }),
        ("directory", |_, file| {
            std::fs::create_dir(file).expect("make a directory")
        }),
        ("dangling", |fixture, file| {
            symlink(fixture.root.join("nowhere"), file).expect("plant a dangling link")
        }),
        ("not-utf8", |_, file| {
            std::fs::write(file, [0xff, 0xfe]).expect("write bytes")
        }),
        ("link-to-file", |fixture, file| {
            let target = fixture.root.join("settings.json");
            write(&target, "{}");
            symlink(&target, file).expect("plant the link to a file")
        }),
        ("too-large", |_, file| {
            File::create(file)
                .and_then(|big| big.set_len(2 << 20))
                .expect("make a sparse file")
        }),
        ("device", |_, file| {
            symlink("/dev/zero", file).expect("plant the link to a device")
        }),
    ];
    for (name, plant) in cases {
        let fixture = Fixture::new(name);
        fixture.worktree("issue-1-own");
        let file = PathBuf::from(fixture.tree("issue-1-own")).join(".claude/settings.json");
        plant(&fixture, &file);
        let (code, stderr) = launch_within_a_minute(&fixture);
        assert_eq!(code, Some(2), "{name}: {stderr}");
        assert!(
            stderr.contains(&file.display().to_string()),
            "{name}: {stderr}"
        );
        assert_eq!(fixture.started_in(), "", "{name}: claude started");
    }
}

#[test]
fn a_relaunch_starts_with_no_settings_file() {
    let fixture = Fixture::new("no-settings");
    fixture.worktree("issue-1-own");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_relaunch_refuses_a_link_at_each_path_under_claude_the_launch_relies_on() {
    for path in [
        "hooks",
        "settings.json",
        "settings.local.json",
        "project.env",
    ] {
        if path.starts_with("settings") && sandbox_refuses(Refused::ClaudeSettings) {
            continue;
        }
        let fixture = Fixture::new(&format!("link-{path}"));
        fixture.worktree("issue-1-own");
        let outside = fixture.root.join("outside");
        write(&outside, "{}");
        let link = PathBuf::from(fixture.tree("issue-1-own"))
            .join(".claude")
            .join(path);
        symlink(&outside, &link).expect("plant the link");
        let out = fixture.launch(&["w5-1"]);
        refused(&fixture, &out);
        let named = format!("{} is a link", link.display());
        assert!(out.stderr.contains(&named), "{path}: {}", out.stderr);
        assert_eq!(fixture.record(&outside), "{}", "{path}");
    }
}

#[test]
fn a_first_launch_refuses_a_link_the_trunk_holds_under_claude_before_writing_through_it() {
    let fixture = Fixture::new("trunk-link");
    let origin = fixture.root.join("origin.git").display().to_string();
    let clone = fixture.root.join("clone");
    git(&fixture.root, &["clone", "-q", &origin, "clone"]);
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).expect("create the target");
    std::fs::create_dir_all(clone.join(".claude")).expect("create the directory");
    symlink(&outside, clone.join(".claude/bin")).expect("plant the link");
    git(&clone, &["add", ".claude/bin"]);
    git(&clone, &["commit", "-qm", "link"]);
    git(&clone, &["push", "-q", "origin", "main"]);
    let out = fixture.launch(&["w5-1"]);
    refused(&fixture, &out);
    assert!(
        out.stderr
            .contains(".worktrees/issue-1/.claude/bin is a link"),
        "{}",
        out.stderr
    );
    let written = std::fs::read_dir(&outside)
        .expect("list the target")
        .count();
    assert_eq!(written, 0, "written through the link");
}

#[test]
fn a_relaunch_leaves_a_binary_that_matches_the_launchers() {
    let fixture = Fixture::new("fresh-binary");
    fixture.worktree("issue-1-own");
    let copy = PathBuf::from(fixture.tree("issue-1-own")).join(".claude/bin/claude-hooks");
    // Held open, so a replacement cannot take the old file's inode number.
    let old = File::open(&copy).expect("open the copy");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!out.stderr.contains("refreshed"), "{}", out.stderr);
    let inode = |found: std::io::Result<std::fs::Metadata>| found.expect("stat a copy").ino();
    assert_eq!(inode(copy.metadata()), inode(old.metadata()), "replaced");
}

#[test]
fn a_relaunch_refuses_a_linked_binary_but_leaves_a_hard_linked_one_whose_bytes_match() {
    for (name, hard) in [("matching-symlink", false), ("matching-hard-link", true)] {
        let fixture = Fixture::new(name);
        fixture.worktree("issue-1-own");
        let copy = PathBuf::from(fixture.tree("issue-1-own")).join(".claude/bin/claude-hooks");
        let outside = fixture.root.join("outside");
        std::fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), &outside).expect("copy the binary");
        std::fs::remove_file(&copy).expect("make room");
        if hard {
            std::fs::hard_link(&outside, &copy).expect("plant the hard link");
        } else {
            symlink(&outside, &copy).expect("plant the link");
        }
        let out = fixture.launch(&["w5-1"]);
        if !hard {
            // A link is refused whatever it leads to: the worker may write its target.
            refused(&fixture, &out);
            let named = format!("{} is a link", copy.display());
            assert!(out.stderr.contains(&named), "{name}: {}", out.stderr);
            continue;
        }
        assert_eq!(out.code, 0, "{name}: {}", out.text());
        assert!(!out.stderr.contains("refreshed"), "{name}: {}", out.stderr);
        assert_eq!(fixture.started_in(), fixture.tree("issue-1-own"), "{name}");
    }
}

#[test]
fn a_refresh_that_cannot_write_refuses_the_launch() {
    let fixture = Fixture::new("read-only-bin");
    fixture.worktree("issue-1-own");
    let copy = PathBuf::from(fixture.tree("issue-1-own")).join(".claude/bin/claude-hooks");
    executable(&copy, "#!/bin/sh\n");
    let bin = copy.parent().expect("a bin directory");
    let mode = |mode| {
        std::fs::set_permissions(bin, std::fs::Permissions::from_mode(mode)).expect("chmod bin")
    };
    mode(0o555);
    let out = fixture.launch(&["w5-1"]);
    // Restored before any assertion, so the fixture can be removed.
    mode(0o755);
    refused(&fixture, &out);
    let named = format!("{}: ", copy.display());
    assert!(out.stderr.contains(&named), "{}", out.stderr);
    assert_eq!(fixture.record(&copy), "#!/bin/sh\n");
}

#[test]
fn a_relaunch_installs_a_missing_binary_and_its_directories() {
    for (name, gone) in [("no-binary", "bin/claude-hooks"), ("no-claude-dir", "")] {
        let fixture = Fixture::new(name);
        fixture.worktree("issue-1-own");
        let claude = PathBuf::from(fixture.tree("issue-1-own")).join(".claude");
        if gone.is_empty() {
            std::fs::remove_dir_all(&claude).expect("remove .claude");
        } else {
            std::fs::remove_file(claude.join(gone)).expect("remove the copy");
        }
        let out = fixture.launch(&["w5-1"]);
        assert_eq!(out.code, 0, "{name}: {}", out.text());
        assert_refreshed(&claude.join("bin/claude-hooks"));
    }
}

#[test]
fn a_refresh_replaces_a_link_left_at_its_temporary_name() {
    let fixture = Fixture::new("planted-new");
    fixture.worktree("issue-1-own");
    let copy = PathBuf::from(fixture.tree("issue-1-own")).join(".claude/bin/claude-hooks");
    executable(&copy, "#!/bin/sh\n");
    let outside = fixture.root.join("outside");
    write(&outside, "keep");
    symlink(&outside, copy.with_file_name("claude-hooks.new")).expect("plant the link");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.record(&outside), "keep");
    assert_refreshed(&copy);
}

#[test]
fn a_refresh_refuses_a_link_on_the_binarys_path_or_a_hard_linked_binary() {
    // The link's place in the worktree, and where under `outside` it points.
    for (name, at, to) in [
        (
            "link-binary",
            ".claude/bin/claude-hooks",
            "bin/claude-hooks",
        ),
        ("link-bin", ".claude/bin", "bin"),
        ("link-claude", ".claude", ""),
        ("hard-link", ".claude/bin/claude-hooks", "bin/claude-hooks"),
    ] {
        let fixture = Fixture::new(name);
        fixture.worktree("issue-1-own");
        let outside = fixture.root.join("outside");
        let target = outside.join("bin/claude-hooks");
        write(&target, "keep");
        let link = PathBuf::from(fixture.tree("issue-1-own")).join(at);
        if link.is_dir() {
            std::fs::remove_dir_all(&link).expect("make room");
        } else {
            std::fs::remove_file(&link).expect("make room");
        }
        if name == "hard-link" {
            std::fs::hard_link(outside.join(to), &link).expect("plant the hard link");
        } else {
            symlink(outside.join(to), &link).expect("plant the link");
        }
        let out = fixture.launch(&["w5-1"]);
        refused(&fixture, &out);
        let named = format!("{} is a link", link.display());
        assert!(out.stderr.contains(&named), "{name}: {}", out.stderr);
        assert_eq!(fixture.record(&target), "keep", "{name}");
        assert!(!target.with_file_name("claude-hooks.new").exists());
    }
}

#[test]
fn a_relaunch_refuses_a_worktree_whose_claude_directory_is_a_link() {
    let fixture = Fixture::new("linked-claude");
    fixture.worktree("issue-1-own");
    let tree = fixture.tree("issue-1-own");
    let claude = format!("{tree}/.claude");
    let moved = format!("{tree}/moved");
    std::fs::rename(&claude, &moved).expect("move .claude");
    std::os::unix::fs::symlink(&moved, &claude).expect("link .claude");
    let out = fixture.launch(&["w5-1"]);
    refused(&fixture, &out);
    assert!(
        out.stderr.contains(&format!(
            "{claude} is a link, which the launch does not follow"
        )),
        "{}",
        out.stderr
    );
}

#[test]
fn a_relaunch_refuses_a_worktree_whose_settings_still_run_the_shell_hooks() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    for (name, settings) in [
        (
            "shell-hooks",
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/comment-pruner.sh"}]}]}}"#,
        ),
        (
            "shell-statusline",
            r#"{"statusLine":{"type":"command","command":"\"$CLAUDE_PROJECT_DIR\"/.claude/statusline.sh"}}"#,
        ),
    ] {
        let fixture = Fixture::new(name);
        fixture.worktree("issue-1-own");
        write(
            Path::new(&format!(
                "{}/.claude/settings.json",
                fixture.tree("issue-1-own")
            )),
            settings,
        );
        let copy = PathBuf::from(fixture.tree("issue-1-own")).join(".claude/bin/claude-hooks");
        executable(&copy, "#!/bin/sh\n");
        let out = fixture.launch(&["w5-1"]);
        refused(&fixture, &out);
        assert!(
            out.stderr.contains("merge the trunk"),
            "{name}: {}",
            out.stderr
        );
        assert_eq!(fixture.record(&copy), "#!/bin/sh\n", "{name}");
    }
}

#[test]
fn a_first_launch_refuses_before_creating_a_worktree_when_mains_binary_is_not_the_launchers() {
    let fixture = Fixture::new("stale-main-binary");
    let copy = fixture.repo.join(".claude/bin/claude-hooks");
    executable(&copy, "#!/bin/sh\n");
    let out = fixture.launch(&["w5-1"]);
    refused(&fixture, &out);
    assert!(out.stderr.contains("refresh it with: cp"), "{}", out.stderr);
    assert!(!Path::new(&fixture.tree("issue-1")).exists());
}

#[test]
fn deny_write_is_each_sibling_worktree_and_the_guarded_paths() {
    let fixture = Fixture::new("deny-write");
    for dir in ["issue-1-own", "other-2", "x9-issue-4-foo"] {
        fixture.worktree(dir);
    }
    let settings = fixture.settings(&["w5-1"]);
    let mut want = fixture.guarded("issue-1-own");
    for sibling in ["other-2", "x9-issue-4-foo"] {
        want.push(fixture.tree(sibling));
        want.push(fixture.admin_dir(sibling));
    }
    assert_eq!(
        strings(&settings["sandbox"]["filesystem"]["denyWrite"]),
        sorted(want)
    );
}

#[test]
fn the_own_worktrees_claude_directory_is_write_denied_whole() {
    let fixture = Fixture::new("claude-dir");
    fixture.worktree("issue-1-own");
    let settings = fixture.settings(&["w5-1"]);
    let sandbox = strings(&settings["sandbox"]["filesystem"]["denyWrite"]);
    let edit = strings(&settings["permissions"]["deny"]);
    let claude = format!("{}/.claude", fixture.tree("issue-1-own"));
    assert!(sandbox.contains(&claude), "no {claude} in {sandbox:?}");
    for rule in [format!("Edit(/{claude})"), format!("Edit(/{claude}/**)")] {
        assert!(edit.contains(&rule), "no {rule} in {edit:?}");
    }
}

#[test]
fn each_git_admin_file_that_redirects_discovery_is_write_denied() {
    let fixture = Fixture::new("admin-files");
    for dir in ["issue-1-own", "other-2"] {
        fixture.worktree(dir);
    }
    let elsewhere = fixture.root.join("elsewhere").display().to_string();
    git(
        &fixture.repo,
        &["worktree", "add", "-q", "-b", "b-out", &elsewhere],
    );
    let settings = fixture.settings(&["w5-1"]);
    let sandbox = strings(&settings["sandbox"]["filesystem"]["denyWrite"]);
    let edit = strings(&settings["permissions"]["deny"]);
    let main = format!("{}/.git/commondir", fixture.repo.display());
    // git writes in its own admin dir. Another one is denied whole: a worker denied only the
    // files could rename the directory and rebuild it.
    let mut paths = fixture.admin_files("issue-1-own").to_vec();
    paths.extend(["other-2", "elsewhere"].map(|id| fixture.admin_dir(id)));
    let own = fixture.admin_dir("issue-1-own");
    assert!(!sandbox.contains(&own), "{sandbox:?}");
    assert!(!edit.contains(&format!("Edit(/{own}/**)")), "{edit:?}");
    if cfg!(target_os = "macos") {
        paths.push(main);
    } else {
        // Linux binds /dev/null over a missing denied path, and git dies on an empty one.
        assert!(!sandbox.contains(&main), "{sandbox:?}");
        assert!(!edit.contains(&format!("Edit(/{main})")), "{edit:?}");
    }
    for path in paths {
        assert!(sandbox.contains(&path), "no {path} in {sandbox:?}");
        let rule = format!("Edit(/{path})");
        assert!(edit.contains(&rule), "no {rule} in {edit:?}");
    }
}

#[test]
fn the_own_admin_dir_is_the_one_whose_gitdir_names_the_worktree_not_its_basename() {
    let fixture = Fixture::new("admin-id");
    // git numbers the second admin dir of a basename: the worktree's own is issue-1-own1.
    let elsewhere = fixture.root.join("elsewhere/issue-1-own");
    let elsewhere = elsewhere.display().to_string();
    git(
        &fixture.repo,
        &["worktree", "add", "-q", "-b", "b-out", &elsewhere],
    );
    fixture.worktree("issue-1-own");
    let settings = fixture.settings(&["w5-1"]);
    let deny = strings(&settings["sandbox"]["filesystem"]["denyWrite"]);
    for file in fixture.admin_files("issue-1-own1") {
        assert!(deny.contains(&file), "no {file} in {deny:?}");
    }
    let own = fixture.admin_dir("issue-1-own1");
    assert!(!deny.contains(&own), "{deny:?}");
    let other = fixture.admin_dir("issue-1-own");
    assert!(deny.contains(&other), "no {other} in {deny:?}");
}

#[test]
fn a_launch_that_cannot_list_the_admin_dirs_refuses() {
    let fixture = Fixture::new("admin-unlisted");
    let admins = fixture.repo.join(".git/worktrees");
    std::fs::create_dir(&admins).expect("create .git/worktrees");
    let mode = |mode| {
        std::fs::set_permissions(&admins, std::fs::Permissions::from_mode(mode))
            .expect("chmod .git/worktrees")
    };
    // git can still add the issue's worktree: it needs to write and search, not to list.
    mode(0o311);
    let out = fixture.launch(&["w5-1"]);
    mode(0o755);
    refused(&fixture, &out);
    let named = format!("{}: ", admins.display());
    assert!(out.stderr.contains(&named), "{}", out.stderr);
}

#[test]
fn each_write_deny_has_an_edit_deny_and_the_own_worktree_has_none() {
    let fixture = Fixture::new("edit-deny");
    for dir in ["issue-1-own", "other-2"] {
        fixture.worktree(dir);
    }
    let settings = fixture.settings(&["w5-1"]);
    let deny = strings(&settings["permissions"]["deny"]);
    let sibling = format!("Edit(/{}/**)", fixture.tree("other-2"));
    assert!(deny.contains(&sibling), "{deny:?}");
    for path in fixture.guarded("issue-1-own") {
        for rule in [format!("Edit(/{path})"), format!("Edit(/{path}/**)")] {
            assert!(deny.contains(&rule), "no {rule} in {deny:?}");
        }
    }
    let own = format!("Edit(/{}/**)", fixture.tree("issue-1-own"));
    assert!(!deny.contains(&own), "{deny:?}");
}

#[test]
fn allow_write_adds_the_handoffs_directory_and_the_shared_git() {
    let fixture = Fixture::new("allow-write");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    let want = vec![
        "/private/tmp".to_owned(),
        "/tmp".to_owned(),
        format!("{}/.git", fixture.repo.display()),
        format!("{}/handoffs", fixture.work.display()),
    ];
    assert_eq!(
        strings(&settings["sandbox"]["filesystem"]["allowWrite"]),
        sorted(want)
    );
}

#[test]
fn no_deny_names_the_handoffs_directory() {
    let fixture = Fixture::new("handoffs");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    let handoffs = format!("{}/handoffs", fixture.work.display());
    let mut denies = strings(&settings["permissions"]["deny"]);
    denies.extend(strings(&settings["sandbox"]["filesystem"]["denyWrite"]));
    assert!(
        !denies.iter().any(|rule| rule.contains(&handoffs)),
        "{denies:?}"
    );
}

#[test]
fn allow_write_adds_the_projects_own_paths() {
    let fixture = Fixture::new("allow-write-project");
    fixture.worktree("issue-1");
    fixture.project_env("WORKER_ALLOWED_WRITES=\"~/.cargo /var/cache/build\"\n");
    let settings = fixture.settings(&["w5-1"]);
    let allowed = strings(&settings["sandbox"]["filesystem"]["allowWrite"]);
    for path in ["~/.cargo", "/var/cache/build"] {
        assert!(allowed.contains(&path.to_owned()), "{allowed:?}");
    }
}

/// How many names, at the head of CREDENTIALS, are relative to a checkout.
const HIDDEN: usize = 8;

const CREDENTIALS: [&str; 35] = [
    ".env*",
    "secrets.env*",
    "secrets.*.env",
    "**/credentials*",
    "**/.env",
    "**/.env.local",
    "**/.env.*.local",
    "**/secrets.env",
    "~/.ssh",
    "~/.config/gh",
    "~/.aws",
    "~/.gnupg",
    "~/.netrc",
    "~/.docker/config.json",
    "~/.docker/key.pem",
    "~/.docker/cert.pem",
    "~/.docker/contexts/tls",
    "~/.docker/machine",
    "~/.minikube",
    "~/.lima",
    "~/.colima",
    "~/.config/colima",
    "~/.config/containers/auth.json",
    "~/.local/share/containers/podman/machine",
    "~/.kube",
    "~/.git-credentials",
    "~/.config/git/credentials",
    "~/.npmrc",
    "~/.cargo/credentials.toml",
    "~/.cargo/credentials",
    "~/.pypirc",
    "~/.config/gcloud",
    "~/.azure",
    "~/Library/Keychains",
    "~/.agent-work/*/private",
];

// Each variable that moves a credential store, and what it moves under the path it names.
const MOVED: [(&str, &[&str]); 20] = [
    ("GH_CONFIG_DIR", &[""]),
    (
        "XDG_CONFIG_HOME",
        &[
            "/gh",
            "/git/credentials",
            "/colima",
            "/containers/auth.json",
        ],
    ),
    ("XDG_RUNTIME_DIR", &["/containers/auth.json"]),
    ("XDG_DATA_HOME", &["/containers/podman/machine"]),
    ("CARGO_HOME", &["/credentials.toml", "/credentials"]),
    ("NPM_CONFIG_USERCONFIG", &[""]),
    ("npm_config_userconfig", &[""]),
    ("CLOUDSDK_CONFIG", &[""]),
    ("AZURE_CONFIG_DIR", &[""]),
    (
        "DOCKER_CONFIG",
        &["/config.json", "/key.pem", "/cert.pem", "/contexts/tls"],
    ),
    ("DOCKER_CERT_PATH", &[""]),
    ("MACHINE_STORAGE_PATH", &[""]),
    ("MINIKUBE_HOME", &["/.minikube"]),
    ("LIMA_HOME", &[""]),
    ("COLIMA_HOME", &[""]),
    ("REGISTRY_AUTH_FILE", &[""]),
    ("AWS_SHARED_CREDENTIALS_FILE", &[""]),
    ("AWS_CONFIG_FILE", &[""]),
    ("GNUPGHOME", &[""]),
    ("KUBECONFIG", &[""]),
];

#[test]
fn the_credential_paths_are_read_denied_to_the_sandbox_and_the_read_tool() {
    let fixture = Fixture::new("deny-read");
    fixture.worktree("issue-1");
    fixture.project_env("WORKER_ALLOWED_READS=\"\"\n");
    let settings = fixture.settings(&["w5-1"]);
    let filesystem = &settings["sandbox"]["filesystem"];
    assert_eq!(
        strings(&filesystem["denyRead"]),
        sorted(credentials(&fixture))
    );
    assert_eq!(filesystem["allowRead"], json!([]));
    let deny = strings(&settings["permissions"]["deny"]);
    for path in CREDENTIALS {
        for rule in [format!("Read({path})"), format!("Read({path}/**)")] {
            assert!(deny.contains(&rule), "no {rule} in {deny:?}");
        }
    }
    // The launcher creates the directories it denies the worker writing, so that none is a
    // mount point the lead later unlinks.
    for dir in ["handoffs", "launch", "private", "logs"] {
        assert!(fixture.work.join(dir).is_dir(), "no {dir}");
    }
    // The lead's private directory, the launch files and the other checkouts' hidden names,
    // each by its absolute path.
    let work = fixture.work.display();
    for path in in_every_checkout(&fixture)
        .into_iter()
        .chain([format!("{work}/private"), format!("{work}/launch")])
    {
        for rule in [format!("Read(/{path})"), format!("Read(/{path}/**)")] {
            assert!(deny.contains(&rule), "no {rule} in {deny:?}");
        }
    }
}

#[test]
fn a_store_an_environment_variable_moves_is_read_denied_where_it_names_it() {
    let fixture = Fixture::new("deny-moved");
    fixture.worktree("issue-1");
    let mut command = fixture.command(&["w5-1"]);
    let mut want = credentials(&fixture);
    let mut rules = Vec::new();
    for (variable, stores) in MOVED {
        // A trailing slash would leave `//**` in a rule.
        command.env(variable, format!("/moved/{variable}/"));
        for store in stores {
            let path = format!("/moved/{variable}{store}");
            rules.extend([format!("Read(/{path})"), format!("Read(/{path}/**)")]);
            want.push(path);
        }
    }
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let file = fixture.work.join("launch/w5-1.settings.json");
    let settings: Value = serde_json::from_str(&fixture.record(&file)).expect("settings JSON");
    assert_eq!(
        strings(&settings["sandbox"]["filesystem"]["denyRead"]),
        sorted(want)
    );
    let deny = strings(&settings["permissions"]["deny"]);
    for rule in rules {
        assert!(deny.contains(&rule), "no {rule} in {deny:?}");
    }
}

#[test]
fn an_empty_store_variable_adds_no_read_deny() {
    let fixture = Fixture::new("deny-moved-empty");
    fixture.worktree("issue-1");
    let mut command = fixture.command(&["w5-1"]);
    for (variable, _) in MOVED {
        command.env(variable, "");
    }
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let file = fixture.work.join("launch/w5-1.settings.json");
    let settings: Value = serde_json::from_str(&fixture.record(&file)).expect("settings JSON");
    assert_eq!(
        strings(&settings["sandbox"]["filesystem"]["denyRead"]),
        sorted(credentials(&fixture))
    );
}

#[test]
fn a_store_variable_with_no_absolute_utf8_path_refuses_before_any_worktree_or_tmux_call() {
    let fixture = Fixture::new("deny-moved-relative");
    let values = [
        OsStr::new("gh"),
        OsStr::new("~/gh"),
        OsStr::from_bytes(b"/moved/\xff"),
    ];
    for (variable, _) in MOVED {
        for value in values {
            let out = run(fixture.command(&["w5-1"]).env(variable, value), "");
            refused(&fixture, &out);
            let named = format!("{variable} must be an absolute UTF-8 path");
            assert!(out.text().contains(&named), "{}", out.text());
        }
    }
    assert!(fixture.tmux_log().is_empty(), "reached tmux");
    assert!(!Path::new(&fixture.tree("issue-1")).exists());
}

#[test]
fn each_kubeconfig_entry_is_read_denied_and_an_empty_one_adds_nothing() {
    let fixture = Fixture::new("deny-kubeconfig-list");
    fixture.worktree("issue-1");
    let mut command = fixture.command(&["w5-1"]);
    command.env("KUBECONFIG", ":/kube/a::/kube/b:");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let file = fixture.work.join("launch/w5-1.settings.json");
    let settings: Value = serde_json::from_str(&fixture.record(&file)).expect("settings JSON");
    let mut want = credentials(&fixture);
    want.extend(["/kube/a", "/kube/b"].map(str::to_owned));
    assert_eq!(
        strings(&settings["sandbox"]["filesystem"]["denyRead"]),
        sorted(want)
    );
}

#[test]
fn a_colon_splits_no_store_variable_but_kubeconfig() {
    let fixture = Fixture::new("deny-moved-colon");
    fixture.worktree("issue-1");
    let mut command = fixture.command(&["w5-1"]);
    command.env("GNUPGHOME", "/moved/a:/moved/b");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let file = fixture.work.join("launch/w5-1.settings.json");
    let settings: Value = serde_json::from_str(&fixture.record(&file)).expect("settings JSON");
    let mut want = credentials(&fixture);
    want.push("/moved/a:/moved/b".to_owned());
    assert_eq!(
        strings(&settings["sandbox"]["filesystem"]["denyRead"]),
        sorted(want)
    );
}

#[test]
fn a_relative_later_kubeconfig_entry_refuses_before_any_worktree_or_tmux_call() {
    let fixture = Fixture::new("deny-kubeconfig-relative");
    let mut command = fixture.command(&["w5-1"]);
    let out = run(command.env("KUBECONFIG", "/kube/a:b"), "");
    refused(&fixture, &out);
    let named = "KUBECONFIG must be an absolute UTF-8 path";
    assert!(out.text().contains(named), "{}", out.text());
    assert!(fixture.tmux_log().is_empty(), "reached tmux");
    assert!(!Path::new(&fixture.tree("issue-1")).exists());
}

#[test]
fn a_store_variable_that_names_dev_null_adds_no_read_deny() {
    let fixture = Fixture::new("deny-moved-null");
    fixture.worktree("issue-1");
    let mut command = fixture.command(&["w5-1"]);
    for (variable, _) in MOVED {
        command.env(variable, "/dev/null");
    }
    command.env("KUBECONFIG", "/dev/null/:/kube/a");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let file = fixture.work.join("launch/w5-1.settings.json");
    let settings: Value = serde_json::from_str(&fixture.record(&file)).expect("settings JSON");
    let mut want = credentials(&fixture);
    want.push("/kube/a".to_owned());
    assert_eq!(
        strings(&settings["sandbox"]["filesystem"]["denyRead"]),
        sorted(want)
    );
    let deny = strings(&settings["permissions"]["deny"]);
    let null = |rule: &String| rule.starts_with("Read(") && rule.contains("dev/null");
    assert!(!deny.iter().any(null), "{deny:?}");
}

#[test]
fn allow_read_is_the_projects_own_paths_and_lifts_no_deny_rule() {
    let fixture = Fixture::new("allow-read-project");
    fixture.worktree("issue-1");
    fixture.project_env("WORKER_ALLOWED_READS=\"~/.ssh/known_hosts ~/.config/gh/hosts.yml\"\n");
    let settings = fixture.settings(&["w5-1"]);
    let filesystem = &settings["sandbox"]["filesystem"];
    assert_eq!(
        strings(&filesystem["allowRead"]),
        ["~/.config/gh/hosts.yml", "~/.ssh/known_hosts"]
    );
    assert_eq!(
        strings(&filesystem["denyRead"]),
        sorted(credentials(&fixture))
    );
    let deny = strings(&settings["permissions"]["deny"]);
    for rule in ["Read(~/.ssh/**)", "Read(~/.config/gh/**)"] {
        assert!(deny.contains(&rule.to_owned()), "no {rule} in {deny:?}");
    }
}

#[test]
fn no_command_leaves_the_sandbox() {
    let fixture = Fixture::new("excluded");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(settings["sandbox"]["excludedCommands"], Value::Null);
}

#[test]
fn the_one_allow_rule_is_the_file_tools_in_the_handoffs_directory() {
    let fixture = Fixture::new("allow-rule");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        settings["permissions"]["allow"],
        json!([format!("Edit(/{}/handoffs/**)", fixture.work.display())])
    );
}

#[test]
fn the_leads_verbs_are_denied_to_the_workers_bash() {
    let fixture = Fixture::new("bash-deny");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    let deny = strings(&settings["permissions"]["deny"]);
    for verb in [
        "board",
        "worker-launch",
        "worker-merge",
        "install-drafts",
        "remove-path",
        "worker-tmux",
        "grant",
        "lead",
        "workers",
        "launch-tick",
    ] {
        for program in [
            exe().as_str(),
            "claude-hooks",
            ".claude/bin/claude-hooks",
            "./.claude/bin/claude-hooks",
        ] {
            let rule = format!("Bash({program} {verb} *)");
            assert!(deny.contains(&rule), "no {rule} in {deny:?}");
        }
    }
}

#[test]
fn a_binary_path_with_a_space_and_an_apostrophe_is_quoted_where_a_shell_reads_it() {
    let fixture = Fixture::new("exe-space");
    fixture.worktree("issue-1");
    let copy = fixture.root.join("it's my bin/claude-hooks");
    std::fs::create_dir_all(fixture.root.join("it's my bin")).expect("create the directory");
    common::writing_executable(|| {
        std::fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), &copy).expect("copy the binary")
    });
    let command = fixture.command(&["w5-1"]);
    let out = run(
        Command::new(&copy)
            .arg("worker-launch")
            .args(command.get_args().skip(1))
            .current_dir(&fixture.repo)
            .envs(
                command
                    .get_envs()
                    .filter_map(|(key, value)| Some((key, value?))),
            ),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    let log = fixture.tmux_log();
    assert!(
        !log.iter().any(|call| call.contains(" source-file ")),
        "{log:?}"
    );
    let file = fixture.work.join("launch/w5-1.settings.json");
    let settings: Value = serde_json::from_str(&fixture.record(&file)).expect("settings JSON");
    let quoted = format!("'{}'", copy.display().to_string().replace('\'', r"'\''"));
    assert_eq!(
        (
            settings["hooks"]["PermissionRequest"][0]["hooks"][0]["command"].as_str(),
            strings(&settings["permissions"]["deny"]).contains(&format!("Bash({quoted} grant *)")),
            strings(&settings["sandbox"]["filesystem"]["denyWrite"])
                .contains(&copy.display().to_string()),
        ),
        (
            Some(format!("{quoted} worker-permission").as_str()),
            true,
            true
        )
    );
}

#[test]
fn a_would_be_prompt_is_denied_and_goes_to_the_permission_hook_alone() {
    let fixture = Fixture::new("hook");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(settings["permissions"]["denyInsteadOfPrompting"], true);
    let command = format!("{} worker-permission", exe());
    assert_eq!(
        settings["hooks"]["PermissionRequest"],
        json!([{"matcher": "*", "hooks": [{"type": "command", "command": command, "timeout": 30}]}])
    );
}

#[test]
fn every_file_tool_goes_through_the_fence_by_the_binarys_own_path() {
    let fixture = Fixture::new("fence");
    fixture.worktree("issue-1");
    let command = format!("{} worker-fence", exe());
    let form = format!("{} message-form", exe());
    assert_eq!(
        fixture.settings(&["w5-1"])["hooks"]["PreToolUse"],
        json!([
            {"matcher": "Edit|Write|MultiEdit|NotebookEdit", "hooks": [{"type": "command", "command": command, "timeout": 30, "onFailure": "block"}]},
            {"matcher": "SendMessage", "hooks": [{"type": "command", "command": form, "timeout": 30, "onFailure": "block"}]},
            {"matcher": "Bash", "hooks": [{"type": "command", "command": format!("{} worker-secrets", exe()), "timeout": 30, "onFailure": "block"}]},
            {"matcher": "mcp__.*", "hooks": [{"type": "command", "command": format!("{} worker-secrets", exe()), "timeout": 30, "onFailure": "block"}]},
        ])
    );
}

#[test]
fn the_sandbox_is_on_with_no_unsandboxed_command_and_a_strict_allowlist() {
    let fixture = Fixture::new("sandbox-on");
    fixture.worktree("issue-1");
    let sandbox = &fixture.settings(&["w5-1"])["sandbox"];
    assert_eq!(
        [
            &sandbox["enabled"],
            &sandbox["failIfUnavailable"],
            &sandbox["allowUnsandboxedCommands"],
            &sandbox["network"]["strictAllowlist"],
        ],
        [&json!(true), &json!(true), &json!(false), &json!(true)]
    );
}

/// The `SSH_AUTH_SOCK=` words of the `env` line that started the worker.
fn agent_words(fixture: &Fixture) -> Vec<String> {
    let log = fixture.tmux_log().join(" ");
    let words = log.split_whitespace();
    let agent = words.filter(|word| word.starts_with("SSH_AUTH_SOCK="));
    agent.map(str::to_owned).collect()
}

#[test]
fn the_sandbox_opens_no_unix_socket() {
    let fixture = Fixture::new("sockets");
    fixture.worktree("issue-1");
    let network = &fixture.settings(&["w5-1"])["sandbox"]["network"];
    // The lead's tmux server listens on one, in the state directory.
    assert_eq!(
        [
            &network["allowAllUnixSockets"],
            &network["allowUnixSockets"]
        ],
        [&Value::Null, &Value::Null]
    );
    assert_eq!(agent_words(&fixture), Vec::<String>::new());
}

#[cfg(target_os = "macos")]
#[test]
fn the_agent_socket_alone_is_opened_under_its_resolved_path() {
    if sandbox_refuses(Refused::UnixSocket) {
        return;
    }
    // Short names: a socket's path holds at most 103 bytes on macOS.
    for (test, home) in [("s-abs", false), ("s-home", true)] {
        let fixture = Fixture::new(test);
        fixture.worktree("issue-1");
        let socket = fixture.root.join("s");
        let _agent = UnixListener::bind(&socket).expect("bind the socket");
        std::fs::create_dir_all(fixture.root.join("home")).expect("create home");
        let link = fixture.root.join("home/a");
        symlink(&socket, &link).expect("link to the socket");
        let value = if home {
            "~/a".to_owned()
        } else {
            link.display().to_string()
        };
        fixture.project_env(&format!("WORKER_SSH_AGENT_SOCK=\"{value}\"\n"));
        let network = &fixture.settings(&["w5-1"])["sandbox"]["network"];
        let socket = socket.display().to_string();
        assert_eq!(
            [
                &network["allowAllUnixSockets"],
                &network["allowUnixSockets"]
            ],
            [&Value::Null, &json!([socket])]
        );
        assert_eq!(agent_words(&fixture), [format!("SSH_AUTH_SOCK={socket}")]);
    }
}

const MCP_NAMING_SSH_AUTH_SOCK: &str =
    r#"{"mcpServers":{"t":{"command":"x","args":["${SSH_AUTH_SOCK}","${KEY}"]}}}"#;

#[test]
fn an_mcp_config_hides_ssh_auth_sock_while_no_agent_socket_is_set() {
    let fixture = Fixture::new("s-mcp-unset");
    fixture.worktree("issue-1");
    fixture.project_env(&format!(
        "WORKER_MCP_CONFIG='{MCP_NAMING_SSH_AUTH_SOCK}'\nWORKER_SSH_AGENT_SOCK=\"\"\n"
    ));
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        settings["sandbox"]["credentials"]["envVars"],
        json!([
            {"name": "KEY", "mode": "deny"},
            {"name": "SSH_AUTH_SOCK", "mode": "deny"}
        ])
    );
}

#[cfg(target_os = "macos")]
#[test]
fn an_mcp_config_leaves_ssh_auth_sock_to_the_agent_socket_once_set() {
    if sandbox_refuses(Refused::UnixSocket) {
        return;
    }
    let fixture = Fixture::new("s-mcp");
    fixture.worktree("issue-1");
    let socket = fixture.root.join("s");
    let _agent = UnixListener::bind(&socket).expect("bind the socket");
    fixture.project_env(&format!(
        "WORKER_MCP_CONFIG='{MCP_NAMING_SSH_AUTH_SOCK}'\nWORKER_SSH_AGENT_SOCK=\"{}\"\n",
        socket.display()
    ));
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        settings["sandbox"]["credentials"]["envVars"],
        json!([{"name": "KEY", "mode": "deny"}])
    );
}

/// Turn commit signing on in the fixture's repository, with each `(key, value)` of `settings`.
fn signing(fixture: &Fixture, settings: &[(&str, &str)]) {
    for (key, value) in [("commit.gpgsign", "true")].iter().chain(settings) {
        git(&fixture.repo, &["config", key, value]);
    }
}

/// SSH signing with the key pair `<folder>/k` under the fixture's home.
fn ssh_signing(fixture: &Fixture, folder: &str) {
    let key = fixture.root.join("home").join(folder).join("k");
    write(&key, "private\n");
    write(&key.with_extension("pub"), "public\n");
    let public = format!("~/{folder}/k.pub");
    signing(
        fixture,
        &[("gpg.format", "ssh"), ("user.signingkey", &public)],
    );
}

/// A launch that must refuse, saying `words`, before anything is created.
fn refused_unsigned(fixture: &Fixture, args: &[&str], words: &[&str]) {
    let out = fixture.launch(args);
    refused(fixture, &out);
    for word in words {
        assert!(out.text().contains(word), "{word}: {}", out.text());
    }
    assert!(!fixture.repo.join(".worktrees/issue-1").exists());
    assert!(!fixture.work.exists());
}

/// A launch that must start a worker, warning about signing only when `warns`.
fn launched_signing(fixture: &Fixture, warns: bool) {
    fixture.worktree("issue-1");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(out.text().contains("gpgsign"), warns, "{}", out.text());
}

#[test]
fn a_hidden_signing_key_with_no_agent_refuses_before_anything() {
    let fixture = Fixture::new("sign-hidden");
    ssh_signing(&fixture, ".ssh");
    let words = [".ssh/k", "WORKER_ALLOWED_READS", "WORKER_SSH_AGENT_SOCK"];
    refused_unsigned(&fixture, &["w5-1"], &words);
    refused_unsigned(&fixture, &["--queue", "w5-1"], &words);
}

#[test]
fn a_listed_public_key_alone_refuses_without_an_agent() {
    let fixture = Fixture::new("sign-pub");
    ssh_signing(&fixture, ".ssh");
    fixture.project_env("WORKER_ALLOWED_READS=\"~/.ssh/k.pub\"\n");
    refused_unsigned(&fixture, &["w5-1"], &[".ssh/k. Set"]);
}

#[test]
fn a_literal_signing_key_with_no_agent_refuses() {
    let fixture = Fixture::new("sign-literal");
    let literal = ("user.signingkey", "key::ssh-ed25519 A");
    signing(&fixture, &[("gpg.format", "ssh"), literal]);
    refused_unsigned(&fixture, &["w5-1"], &["literal", "WORKER_SSH_AGENT_SOCK"]);
}

#[test]
fn a_hidden_gnupg_folder_refuses() {
    let fixture = Fixture::new("sign-gpg");
    signing(&fixture, &[]);
    refused_unsigned(&fixture, &["w5-1"], &[".gnupg", "gpg.format=ssh"]);
}

#[test]
fn a_reopened_gnupg_folder_warns_and_launches() {
    for (test, listed) in [
        ("sign-gpg-dir", "~/.gnupg"),
        ("sign-gpg-file", "~/.gnupg/k"),
    ] {
        let fixture = Fixture::new(test);
        signing(&fixture, &[]);
        fixture.project_env(&format!("WORKER_ALLOWED_READS=\"{listed}\"\n"));
        launched_signing(&fixture, true);
    }
}

#[test]
fn a_worker_that_can_read_its_signing_key_launches() {
    for (test, folder, env) in [
        ("sign-folder", ".ssh", "WORKER_ALLOWED_READS=\"~/.ssh\"\n"),
        ("sign-outside", "keys", ""),
        (
            "sign-excluded",
            ".ssh",
            "WORKER_EXCLUDED_COMMANDS=\"git:*\"\n",
        ),
    ] {
        let fixture = Fixture::new(test);
        ssh_signing(&fixture, folder);
        fixture.project_env(env);
        launched_signing(&fixture, false);
    }
}

#[test]
fn a_hidden_key_launches_with_signing_off_or_a_custom_program() {
    for (test, key, value) in [
        ("sign-off", "commit.gpgsign", "false"),
        ("sign-program", "gpg.ssh.program", "op-ssh-sign"),
    ] {
        let fixture = Fixture::new(test);
        ssh_signing(&fixture, ".ssh");
        git(&fixture.repo, &["config", key, value]);
        launched_signing(&fixture, false);
    }
}

#[test]
fn a_listed_private_key_alone_refuses_without_an_agent() {
    let fixture = Fixture::new("sign-priv");
    ssh_signing(&fixture, ".ssh");
    fixture.project_env("WORKER_ALLOWED_READS=\"~/.ssh/k\"\n");
    refused_unsigned(&fixture, &["w5-1"], &[".ssh/k.pub. Set"]);
}

/// Name the certificate `home/.ssh/k-cert.pub` as the signing key.
fn sign_with_certificate(fixture: &Fixture) {
    ssh_signing(fixture, ".ssh");
    write(&fixture.root.join("home/.ssh/k-cert.pub"), "cert");
    git(
        &fixture.repo,
        &["config", "user.signingkey", "~/.ssh/k-cert.pub"],
    );
}

#[test]
fn a_certificate_needs_its_private_key_readable() {
    let fixture = Fixture::new("sign-cert");
    sign_with_certificate(&fixture);
    fixture.project_env("WORKER_ALLOWED_READS=\"~/.ssh/k-cert.pub\"\n");
    refused_unsigned(&fixture, &["w5-1"], &[".ssh/k. Set"]);
}

#[cfg(target_os = "macos")]
#[test]
fn an_agent_does_not_read_a_certificates_key_from_the_pub_beside_it() {
    if sandbox_refuses(Refused::UnixSocket) {
        return;
    }
    let fixture = Fixture::new("sign-a-cert");
    sign_with_certificate(&fixture);
    let socket = fixture.root.join("s");
    let _agent = UnixListener::bind(&socket).expect("bind the socket");
    fixture.project_env(&format!(
        "WORKER_ALLOWED_READS=\"~/.ssh/k.pub\"\nWORKER_SSH_AGENT_SOCK=\"{}\"\n",
        socket.display()
    ));
    launched_signing(&fixture, true);
}

#[test]
fn a_bare_literal_key_and_x509_refuse() {
    let literal = [("gpg.format", "ssh"), ("user.signingkey", "ssh-ed25519 A")];
    let x509 = [("gpg.format", "x509")];
    for (test, settings, word) in [
        ("sign-bare", &literal[..], "literal"),
        ("sign-x509", &x509[..], ".gnupg"),
    ] {
        let fixture = Fixture::new(test);
        signing(&fixture, settings);
        refused_unsigned(&fixture, &["w5-1"], &[word]);
    }
}

#[test]
fn the_check_is_skipped_only_where_it_cannot_judge() {
    for (test, env) in [
        ("sign-glob", "WORKER_ALLOWED_READS=\"~/.ssh/*\"\n"),
        ("sign-rel", "WORKER_ALLOWED_READS=\"keys/k\"\n"),
        ("sign-git", "WORKER_EXCLUDED_COMMANDS=\"g*\"\n"),
        // Split on spaces, so the last entry is a lone `*`.
        ("sign-env-push", "WORKER_EXCLUDED_COMMANDS=\"git push *\"\n"),
    ] {
        let fixture = Fixture::new(test);
        ssh_signing(&fixture, ".ssh");
        fixture.project_env(env);
        launched_signing(&fixture, false);
    }
    let fixture = Fixture::new("sign-gpg-program");
    signing(&fixture, &[("gpg.program", "x")]);
    launched_signing(&fixture, false);

    // An absolute entry, openpgp's program under SSH signing and the stock tool skip nothing.
    let fixture = Fixture::new("sign-unskipped");
    ssh_signing(&fixture, ".ssh");
    git(&fixture.repo, &["config", "gpg.program", "x"]);
    let stock = "/usr/bin/ssh-keygen";
    git(&fixture.repo, &["config", "gpg.ssh.program", stock]);
    fixture.project_env("WORKER_ALLOWED_READS=\"/nowhere\"\n");
    refused_unsigned(&fixture, &["w5-1"], &[".ssh/k"]);
}

#[test]
fn the_gnupg_folder_checked_is_gnupghome_unless_empty() {
    let fixture = Fixture::new("sign-gpg-moved");
    signing(&fixture, &[]);
    let moved = fixture.root.join("gpg").display().to_string();
    for (home, word) in [(moved.as_str(), moved.as_str()), ("", ".gnupg")] {
        let out = run(fixture.command(&["w5-1"]).env("GNUPGHOME", home), "");
        refused(&fixture, &out);
        assert!(out.text().contains(word), "{}", out.text());
    }
}

#[test]
fn a_key_named_through_a_link_into_a_hidden_folder_refuses() {
    let fixture = Fixture::new("sign-link");
    ssh_signing(&fixture, ".ssh");
    let home = fixture.root.join("home");
    symlink(home.join(".ssh"), home.join("keys")).expect("link the folder");
    git(
        &fixture.repo,
        &["config", "user.signingkey", "~/keys/k.pub"],
    );
    refused_unsigned(&fixture, &["w5-1"], &[".ssh/k"]);
}

#[test]
fn signing_turned_on_as_yes_is_checked() {
    let fixture = Fixture::new("sign-yes");
    ssh_signing(&fixture, ".ssh");
    git(&fixture.repo, &["config", "commit.gpgsign", "yes"]);
    refused_unsigned(&fixture, &["w5-1"], &[".ssh/k"]);
}

/// SSH signing, a hidden key and `added` in the settings file `file`, which starts as the
/// template. `env` is added at the top level, every other key under `sandbox`.
fn signing_with_settings(test: &str, file: &str, added: Value) -> Fixture {
    let fixture = Fixture::new(test);
    ssh_signing(&fixture, ".ssh");
    let mut merged: Value = serde_json::from_str(SETTINGS).expect("the template is JSON");
    for (key, value) in added.as_object().expect("an object") {
        if key == "env" {
            merged[key] = value.clone();
        } else {
            merged["sandbox"][key] = value.clone();
        }
    }
    write(&fixture.root.join(file), &merged.to_string());
    fixture
}

fn launched_with_settings(test: &str, file: &str, added: Value, warns: bool) {
    launched_signing(&signing_with_settings(test, file, added), warns);
}

#[test]
fn the_templates_sandbox_keys_count() {
    let template = "repo/.claude/worker/worker-settings.json";
    let read = json!({"filesystem": {"allowRead": ["~/.ssh"]}});
    launched_with_settings("sign-t-read", template, read, false);
    let excluded = json!({"excludedCommands": ["git commit:*"]});
    launched_with_settings("sign-t-git", template, excluded, false);
    launched_with_settings("sign-t-off", template, json!({"enabled": false}), false);
    // A socket may be an agent's, so the hidden key only warns.
    let socket = json!({"network": {"allowUnixSockets": ["/a"]}});
    launched_with_settings("sign-t-sock", template, socket, true);
    let every = json!({"network": {"allowAllUnixSockets": true}});
    launched_with_settings("sign-t-socks", template, every, true);
    let env = json!({"env": {"GIT_CONFIG_GLOBAL": "/x"}});
    launched_with_settings("sign-t-env", template, env, false);
}

#[test]
fn each_settings_file_claude_loads_counts() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    for (test, file) in [
        ("sign-m", "repo/.claude/settings.json"),
        ("sign-m-local", "repo/.claude/settings.local.json"),
        ("sign-u-read", "home/.claude/settings.json"),
    ] {
        let read = json!({"filesystem": {"allowRead": ["~/.ssh"]}});
        launched_with_settings(test, file, read, false);
    }
}

#[test]
fn the_users_excluded_git_commands_count() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let excluded = json!({"excludedCommands": ["git*"]});
    launched_with_settings("sign-u", "home/.claude/settings.json", excluded, false);
}

#[test]
fn only_an_excluded_command_that_may_commit_turns_the_check_off() {
    let fixture = Fixture::new("sign-no-commit");
    ssh_signing(&fixture, ".ssh");
    fixture.project_env("WORKER_EXCLUDED_COMMANDS=\"gitleaks:* git\"\n");
    refused_unsigned(&fixture, &["w5-1"], &[".ssh/k"]);

    let template = "repo/.claude/worker/worker-settings.json";
    let excluded = json!({"excludedCommands": ["git clone *", "git ls-remote:*"]});
    let fixture = signing_with_settings("sign-t-clone", template, excluded);
    refused_unsigned(&fixture, &["w5-1"], &[".ssh/k"]);
    let excluded = json!({"excludedCommands": ["*"]});
    launched_with_settings("sign-t-star", template, excluded, false);

    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let file = "home/.claude/settings.json";
    let excluded = json!({"excludedCommands": ["git push:*", "git fetch *"]});
    let fixture = signing_with_settings("sign-u-push", file, excluded);
    refused_unsigned(&fixture, &["w5-1"], &[".ssh/k"]);
    let excluded = json!({"excludedCommands": ["git merge:*"]});
    launched_with_settings("sign-u-merge", file, excluded, false);
}

#[cfg(target_os = "macos")]
#[test]
fn an_agent_needs_only_one_readable_key_file_or_a_literal_key() {
    if sandbox_refuses(Refused::UnixSocket) {
        return;
    }
    for (test, key, listed) in [
        ("sign-a-pub", "~/.ssh/k", "~/.ssh/k.pub"),
        ("sign-a-priv", "~/.ssh/k", "~/.ssh/k"),
        ("sign-a-lit", "key::ssh-ed25519 A", ""),
    ] {
        let fixture = Fixture::new(test);
        ssh_signing(&fixture, ".ssh");
        git(&fixture.repo, &["config", "user.signingkey", key]);
        let socket = fixture.root.join("s");
        let _agent = UnixListener::bind(&socket).expect("bind the socket");
        fixture.project_env(&format!(
            "WORKER_ALLOWED_READS=\"{listed}\"\nWORKER_SSH_AGENT_SOCK=\"{}\"\n",
            socket.display()
        ));
        launched_signing(&fixture, false);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn an_agent_socket_launches_and_warns_only_with_no_readable_public_key() {
    if sandbox_refuses(Refused::UnixSocket) {
        return;
    }
    for (test, listed, warns) in [
        ("sign-agent", "~/.ssh/k.pub", false),
        ("sign-agent-hidden", "", true),
    ] {
        let fixture = Fixture::new(test);
        ssh_signing(&fixture, ".ssh");
        let socket = fixture.root.join("s");
        let _agent = UnixListener::bind(&socket).expect("bind the socket");
        fixture.project_env(&format!(
            "WORKER_ALLOWED_READS=\"{listed}\"\nWORKER_SSH_AGENT_SOCK=\"{}\"\n",
            socket.display()
        ));
        launched_signing(&fixture, warns);
    }
}

/// A launch that must refuse, naming the key, before any worktree exists.
fn refused_agent_socket(fixture: &Fixture, value: &str) {
    fixture.project_env(&format!("WORKER_SSH_AGENT_SOCK=\"{value}\"\n"));
    let out = fixture.launch(&["w5-1"]);
    refused(fixture, &out);
    assert!(
        out.text().contains("WORKER_SSH_AGENT_SOCK"),
        "{}",
        out.text()
    );
    assert!(!fixture.repo.join(".worktrees/issue-1").exists(), "{value}");
}

#[cfg(target_os = "macos")]
#[test]
fn an_agent_socket_that_is_relative_missing_or_no_socket_refuses() {
    if sandbox_refuses(Refused::UnixSocket) {
        return;
    }
    let fixture = Fixture::new("s-bad");
    // The launch runs in the main checkout, so only the form of `s` is wrong.
    let _agent = UnixListener::bind(fixture.root.join("s")).expect("bind the socket");
    symlink(fixture.root.join("s"), fixture.repo.join("s")).expect("link to the socket");
    let missing = fixture.root.join("none").display().to_string();
    let file = fixture.repo.join("f").display().to_string();
    let directory = fixture.root.display().to_string();
    for value in ["s", &missing, &file, &directory] {
        refused_agent_socket(&fixture, value);
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn an_agent_socket_refuses_the_launch_off_macos() {
    let fixture = Fixture::new("s-linux");
    let socket = fixture.root.join("s");
    let _agent = UnixListener::bind(&socket).expect("bind the socket");
    refused_agent_socket(&fixture, &socket.display().to_string());
}

#[test]
fn the_network_allowlist_is_githubs_hosts_plus_the_projects_own() {
    let fixture = Fixture::new("domains");
    fixture.worktree("issue-1");
    fixture.project_env("WORKER_ALLOWED_DOMAINS=\"registry.example *.cdn.example\"\n");
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        settings["sandbox"]["network"]["allowedDomains"],
        json!([
            "github.com",
            "api.github.com",
            "ssh.github.com",
            "*.githubusercontent.com",
            "registry.example",
            "*.cdn.example"
        ])
    );
}

#[test]
fn the_question_tool_is_off() {
    let fixture = Fixture::new("questions");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    let deny = strings(&settings["permissions"]["deny"]);
    assert!(deny.contains(&"AskUserQuestion".to_owned()), "{deny:?}");
}

#[test]
fn what_a_worker_works_with_is_not_denied() {
    let fixture = Fixture::new("keep-list");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    let deny = strings(&settings["permissions"]["deny"]);
    let reviewers = [
        "correctness",
        "perf",
        "qa",
        "quality",
        "requirements",
        "security",
        "simplicity",
        "validator",
    ]
    .map(|area| format!("Agent(review:review-{area})"));
    let tools = [
        "Agent",
        "Agent(Plan)",
        "Bash",
        "Edit",
        "Monitor",
        "NotebookEdit",
        "Read",
        "SendMessage",
        "Skill",
        "TaskStop",
        "ToolSearch",
        "Write",
    ];
    for kept in tools
        .into_iter()
        .chain(reviewers.iter().map(String::as_str))
    {
        assert!(!deny.iter().any(|rule| rule == kept), "{kept} is denied");
    }
}

#[test]
fn the_session_check_lists_the_exact_workers_session_on_the_state_socket() {
    let fixture = Fixture::new("list-windows");
    fixture.worktree("issue-1");
    fixture.launch(&["w5-1"]);
    assert_eq!(
        fixture.tmux_log().first(),
        Some(&format!(
            "-S {} list-windows -t =workers -F #W",
            fixture.socket()
        ))
    );
}

#[test]
fn the_window_is_detached_named_after_the_worker_and_starts_claude_in_its_worktree() {
    let fixture = Fixture::new("new-window");
    fixture.worktree("issue-1");
    fixture.launch(&["w5-1"]);
    let launch = format!("{}/launch/w5-1", fixture.work.display());
    let want = format!(
        "-S {} new-window -d -P -F #{{pane_id}} -t =workers: -n w5-1 -c {tree} -- env AGENT_WORKER=w5-1 AGENT_LEAD={LEAD} AGENT_WORK={work} AGENT_WORKTREE={tree} AGENT_GH_REPO=acme/tool AGENT_APPROVED_PLANS={work}/approved-plans AGENT_GIT_COMMON_DIR={repo}/.git claude --name w5-1 Start on issue #1: read it and your newest handoff if there is one, then follow your standing instructions. --append-system-prompt-file {launch}.prompt.md --strict-mcp-config --mcp-config {launch}.mcp.json --settings {launch}.settings.json --no-chrome --model sonnet ; set-option -w -t =workers:=w5-1 remain-on-exit on",
        fixture.socket(),
        tree = fixture.tree("issue-1"),
        work = fixture.work.display(),
        repo = fixture.repo.display(),
    );
    assert_eq!(fixture.tmux_log().get(1), Some(&want));
}

#[test]
fn a_started_claudes_window_stops_keeping_its_pane_once_claude_is_up() {
    let fixture = Fixture::new("remain-off");
    fixture.worktree("issue-1");
    fixture.launch(&["w5-1"]);
    assert_eq!(
        // The title and the bindings come after it.
        fixture.tmux_log().iter().rev().nth(2),
        Some(&format!(
            "-S {} display-message -p -t %7 #{{pane_dead}} ; if-shell -F -t %7 #{{?pane_dead,0,1}} set-option -wu -t %7 remain-on-exit",
            fixture.socket()
        ))
    );
}

#[test]
fn an_extra_argument_ending_in_a_semicolon_reaches_tmux_escaped() {
    let fixture = Fixture::new("semicolon");
    fixture.worktree("issue-1");
    fixture.launch(&["w5-1", "fix it;", ";", "a;b"]);
    let log = fixture.tmux_log();
    let opened = log.get(1).map(String::as_str).unwrap_or("");
    assert!(
        opened.contains(r" fix it\; \; a;b ; set-option"),
        "{opened}"
    );
}

#[test]
fn an_extra_argument_ending_in_an_escaped_semicolon_is_refused() {
    let fixture = Fixture::new("escaped-semicolon");
    fixture.worktree("issue-1");
    let out = fixture.launch(&["w5-1", r"fix it\;"]);
    refused(&fixture, &out);
}

#[test]
fn claudes_pane_is_recorded_in_the_windows_option() {
    let fixture = Fixture::new("record-pane");
    fixture.worktree("issue-1");
    fixture.launch(&["w5-1"]);
    assert_eq!(
        fixture.tmux_log().get(2),
        Some(&format!(
            "-S {} set-option -w -t %7 @worker_pane %7",
            fixture.socket()
        ))
    );
}

#[test]
fn a_claude_that_has_exited_by_the_check_fails_the_launch() {
    let fixture = Fixture::new("pane-dead");
    fixture.worktree("issue-1");
    let out = run(fixture.command(&["w5-1"]).env("PANE_DEAD", "1"), "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(!out.stdout.contains("started"), "{}", out.text());
}

#[test]
fn claude_runs_with_its_name_lead_state_repository_plans_file_and_worktree_in_its_environment() {
    let fixture = Fixture::new("worker-env");
    fixture.worktree("issue-1");
    fixture.launch(&["w5-1"]);
    let work = fixture.work.display();
    assert_eq!(
        fixture.record(&fixture.root.join("env")),
        format!(
            "w5-1\n{work}\nacme/tool\n{work}/approved-plans\n{}\n{LEAD}\n",
            fixture.tree("issue-1")
        )
    );
}

#[test]
fn the_repository_is_read_off_origins_push_url_in_either_form() {
    let fixture = Fixture::new("repo-forms");
    fixture.worktree("issue-1");
    for (url, repo) in [
        ("git@host.example:o-1/n.2.git", "o-1/n.2"),
        ("https://host.example/o/n", "o/n"),
        ("ssh://git@host.example:22/o/n.git", "o/n"),
    ] {
        let push = ["remote", "set-url", "--push", "origin", url];
        git(&fixture.repo, &push);
        fixture.launch(&["w5-1"]);
        let env = fixture.record(&fixture.root.join("env"));
        assert_eq!(env.lines().nth(2), Some(repo), "url {url}");
    }
}

#[test]
fn an_origin_that_names_no_repository_refuses_before_any_tmux_call() {
    let fixture = Fixture::new("repo-none");
    for url in [
        "/srv/git/o/n.git",
        "git@host.example:n.git",
        "https://host.example/n",
        "https://host.example/o/-n",
        "https://host.example/-o/n",
        "https://host.example/group/o/n.git",
        "git@host.example:o/n/",
    ] {
        let push = ["remote", "set-url", "--push", "origin", url];
        git(&fixture.repo, &push);
        refused(&fixture, &fixture.launch(&["w5-1"]));
        assert!(fixture.tmux_log().is_empty(), "url {url} reached tmux");
    }
}

fn plugin_dirs(args: &[String]) -> Vec<&String> {
    args.iter()
        .enumerate()
        .filter(|(_, arg)| *arg == "--plugin-dir")
        .map(|(at, _)| &args[at + 1])
        .collect()
}

#[test]
fn a_worker_loads_the_main_checkouts_review_core_and_engineering_plugins() {
    let fixture = Fixture::new("review-plugin");
    for name in ["review", "core", "engineering"] {
        write(
            &fixture
                .repo
                .join(format!("plugins/{name}/.claude-plugin/plugin.json")),
            "{}",
        );
    }
    fixture.worktree("issue-1");
    fixture.settings(&["w5-1"]);
    let args = fixture.claude_args();
    assert_eq!(
        plugin_dirs(&args),
        [
            &fixture.repo.join("plugins/review").display().to_string(),
            &fixture.repo.join("plugins/core").display().to_string(),
            &fixture
                .repo
                .join("plugins/engineering")
                .display()
                .to_string()
        ]
    );
}

/// Settings that take their hooks from the `guards` plugin.
const FROM_PLUGIN: &str = r#"{"enabledPlugins": {"guards@claude-code-config": true}}"#;

/// Settings that wire the git and push guards themselves, the plugin enabled or not.
const WIRED: &str = r#"{"enabledPlugins": {"guards@claude-code-config": true},
"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [
{"type": "command", "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/bin/claude-hooks git-safety"},
{"type": "command", "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/bin/claude-hooks push-gate"}]}]}}"#;

/// A fixture whose worktree has `settings`, with the plugins `held` in the main checkout.
fn guarded(test: &str, settings: &str, held: &[&str]) -> Fixture {
    let fixture = Fixture::new(test);
    for dir in held {
        write(
            &fixture
                .repo
                .join(format!("{dir}/.claude-plugin/plugin.json")),
            "{}",
        );
    }
    fixture.worktree("issue-1");
    write(
        &Path::new(&fixture.tree("issue-1")).join(".claude/settings.json"),
        settings,
    );
    fixture
}

#[test]
fn a_worker_whose_settings_take_their_hooks_from_guards_loads_the_main_checkouts_copy() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    for dir in ["plugins/guards", "vendor/claude-code-config/plugins/guards"] {
        let fixture = guarded("guards-plugin", FROM_PLUGIN, &[dir]);
        fixture.settings(&["w5-1"]);
        assert_eq!(
            plugin_dirs(&fixture.claude_args()),
            [&fixture.repo.join(dir).display().to_string()]
        );
    }
}

#[test]
fn a_worker_whose_settings_wire_the_guards_loads_no_second_copy() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let fixture = guarded("guards-wired", WIRED, &["plugins/guards"]);
    fixture.settings(&["w5-1"]);
    assert!(plugin_dirs(&fixture.claude_args()).is_empty());
}

#[test]
fn a_first_launch_loads_guards_in_the_worktree_it_creates() {
    let fixture = Fixture::new("guards-new-tree");
    let plugin = fixture.repo.join("plugins/guards");
    write(&plugin.join(".claude-plugin/plugin.json"), "{}");
    fixture.settings(&["w5-1"]);
    assert_eq!(
        plugin_dirs(&fixture.claude_args()),
        [&plugin.display().to_string()]
    );
}

#[test]
fn settings_that_wire_one_guard_or_none_still_load_the_folder() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let only_git = WIRED.replace("push-gate", "tool-result-size");
    let only_push = WIRED.replace("git-safety", "tool-result-size");
    for (name, settings) in [
        ("guards-only-git", only_git.as_str()),
        ("guards-only-push", only_push.as_str()),
        ("guards-empty", "{}"),
    ] {
        let fixture = guarded(name, settings, &["plugins/guards"]);
        fixture.settings(&["w5-1"]);
        assert_eq!(
            plugin_dirs(&fixture.claude_args()),
            [&fixture.repo.join("plugins/guards").display().to_string()],
            "{name}"
        );
    }
}

#[test]
fn a_disabled_guards_plugin_with_no_folder_refuses_nothing() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let settings = r#"{"enabledPlugins": {"guards@claude-code-config": false}}"#;
    let fixture = guarded("guards-disabled", settings, &[]);
    fixture.settings(&["w5-1"]);
    assert!(plugin_dirs(&fixture.claude_args()).is_empty());
}

#[test]
fn a_launch_that_would_leave_the_worker_without_guards_is_refused() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let fixture = guarded("guards-missing", FROM_PLUGIN, &[]);
    let out = fixture.launch(&["w5-1"]);
    refused(&fixture, &out);
    assert!(out.stderr.contains("plugins/guards"), "{}", out.stderr);
    let log = fixture.tmux_log();
    assert!(
        !log.iter().any(|call| call.contains("new-window")),
        "claude was started: {log:?}"
    );
}

/// Settings that enable two plugins no folder of the main checkout holds.
const FROM_INSTALLS: &str = r#"{"enabledPlugins":
{"guards@claude-code-config": true, "review@claude-code-config": true}}"#;

/// List an install of `guards` and of `review` for the fixture's project; their folders.
fn list_installs(fixture: &Fixture) -> [String; 2] {
    let mut rows = Vec::new();
    let installs = ["guards", "review"].map(|name| {
        let folder = fixture.root.join("cache").join(name);
        write(&folder.join(".claude-plugin/plugin.json"), "{}");
        rows.push(serde_json::json!({
            "id": format!("{name}@claude-code-config"), "scope": "project", "enabled": true,
            "installPath": folder, "projectPath": fixture.repo,
        }));
        folder.display().to_string()
    });
    write(
        &fixture.root.join("plugins.json"),
        &Value::from(rows).to_string(),
    );
    installs
}

#[test]
fn a_worker_loads_the_installs_of_the_plugins_the_main_checkout_has_no_folder_for() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    // Only the main checkout enables `review`.
    for (name, worktree) in [("installed", FROM_PLUGIN), ("installed-main-only", "{}")] {
        let fixture = guarded(name, worktree, &[]);
        write(&fixture.repo.join(".claude/settings.json"), FROM_INSTALLS);
        let [guards, review] = &list_installs(&fixture);
        fixture.settings(&["w5-1"]);
        assert_eq!(plugin_dirs(&fixture.claude_args()), [review, guards]);
    }
}

#[test]
fn a_plugins_folder_wins_over_its_install_and_no_list_is_asked() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let held = ["plugins/guards", "plugins/review"];
    for (name, list) in [("folder-first", None), ("folder-only", Some("no list\n"))] {
        let fixture = guarded(name, FROM_INSTALLS, &held);
        write(&fixture.repo.join(".claude/settings.json"), FROM_INSTALLS);
        list_installs(&fixture);
        if let Some(list) = list {
            write(&fixture.root.join("plugins.json"), list);
        }
        fixture.settings(&["w5-1"]);
        let folder = |dir: &str| fixture.repo.join(dir).display().to_string();
        assert_eq!(
            plugin_dirs(&fixture.claude_args()),
            [&folder(held[1]), &folder(held[0])]
        );
    }
}

#[test]
fn guards_enabled_in_the_main_checkout_alone_and_installed_nowhere_refuses() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    for (name, worktree, why) in [
        ("guards-main-only", "{}", "plugins/guards"),
        ("guards-conflicted", "<<<<<<< HEAD\n{}", "is not JSON"),
    ] {
        let fixture = guarded(name, worktree, &[]);
        write(&fixture.repo.join(".claude/settings.json"), FROM_PLUGIN);
        let out = fixture.launch(&["w5-1"]);
        refused(&fixture, &out);
        assert!(out.stderr.contains(why), "{}", out.stderr);
    }
}

#[test]
fn a_launch_whose_plugin_list_is_unreadable_is_refused() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let fixture = guarded("plugin-list", FROM_PLUGIN, &[]);
    write(&fixture.root.join("plugins.json"), "no list\n");
    let out = fixture.launch(&["w5-1"]);
    refused(&fixture, &out);
    // With the colon: the refusal for a missing install names the command too.
    assert!(
        out.stderr.contains("claude plugin list: "),
        "{}",
        out.stderr
    );
}

#[test]
fn a_worktree_with_no_settings_is_refused_when_the_main_checkout_enables_guards() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let fixture = Fixture::new("guards-uncommitted");
    let guards = fixture
        .repo
        .join("plugins/guards/.claude-plugin/plugin.json");
    write(&guards, "{}");
    write(&fixture.repo.join(".claude/settings.json"), FROM_PLUGIN);
    fixture.worktree("issue-1");
    let out = fixture.launch(&["w5-1"]);
    refused(&fixture, &out);
    assert!(
        out.stderr.contains("without the project's settings"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_worker_in_a_repository_without_the_plugins_loads_none() {
    let fixture = Fixture::new("no-review-plugin");
    fixture.worktree("issue-1");
    fixture.settings(&["w5-1"]);
    assert!(plugin_dirs(&fixture.claude_args()).is_empty());
}

/// What the launch's copy holds, which is the path claude got for `--mcp-config`.
fn mcp_copy(fixture: &Fixture) -> String {
    let args = fixture.claude_args();
    assert!(args.contains(&"--strict-mcp-config".to_owned()));
    let at = args.iter().position(|arg| arg == "--mcp-config");
    let path = fixture.work.join("launch/w5-1.mcp.json");
    assert_eq!(
        args[at.expect("an --mcp-config") + 1],
        path.display().to_string()
    );
    std::fs::read_to_string(path).expect("the launch copy")
}

#[test]
fn a_worker_loads_no_mcp_server() {
    let fixture = Fixture::new("mcp");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        (
            mcp_copy(&fixture).as_str(),
            &settings["disableClaudeAiConnectors"]
        ),
        (r#"{"mcpServers":{}}"#, &json!(true))
    );
}

#[test]
fn the_worktree_git_file_is_denied_to_the_sandbox_and_the_file_tools() {
    let fixture = Fixture::new("git-file");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    let file = format!("{}/.git", fixture.tree("issue-1"));
    assert!(strings(&settings["sandbox"]["filesystem"]["denyWrite"]).contains(&file));
    assert!(strings(&settings["permissions"]["deny"]).contains(&format!("Edit(/{file})")));
}

#[test]
fn the_mcp_copy_is_readable_by_its_owner_only_even_over_an_older_one() {
    let fixture = Fixture::new("mcp-mode");
    fixture.worktree("issue-1");
    let path = fixture.work.join("launch/w5-1.mcp.json");
    std::fs::create_dir_all(fixture.work.join("launch")).expect("make launch/");
    write(&path, "old");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    fixture.settings(&["w5-1"]);
    let mode = path.metadata().expect("stat the copy").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(mcp_copy(&fixture), r#"{"mcpServers":{}}"#);
}

#[test]
fn claude_gets_a_copy_of_the_checked_config_file() {
    let fixture = Fixture::new("mcp-config");
    fixture.worktree("issue-1");
    let source = fixture.repo.join("mcp.json");
    write(&source, "{\"mcpServers\":{\"t\":{}}}\n");
    fixture.project_env("WORKER_MCP_CONFIG=\"mcp.json\"\n");
    fixture.settings(&["w5-1"]);
    write(&source, "{\"mcpServers\":{\"other\":{}}}\n");
    assert_eq!(mcp_copy(&fixture), "{\"mcpServers\":{\"t\":{}}}\n");
}

#[test]
fn the_mcp_config_file_and_what_it_links_to_are_read_denied() {
    let fixture = Fixture::new("mcp-config-denied");
    fixture.worktree("issue-1");
    let source = fixture.repo.join("mcp.json");
    let target = fixture.repo.join("servers.json");
    write(&target, "{\"mcpServers\":{}}\n");
    std::os::unix::fs::symlink(&target, &source).expect("link the config");
    // A `./` in the setting is not part of the denied path.
    fixture.project_env("WORKER_MCP_CONFIG=\"./mcp.json\"\n");
    let settings = fixture.settings(&["w5-1"]);
    let read = strings(&settings["sandbox"]["filesystem"]["denyRead"]);
    let deny = strings(&settings["permissions"]["deny"]);
    for path in [source, target] {
        let path = path.display().to_string();
        assert!(read.contains(&path), "no {path} in {read:?}");
        let rule = format!("Read(/{path})");
        assert!(deny.contains(&rule), "no {rule} in {deny:?}");
    }
}

#[test]
fn a_plain_mcp_config_file_is_read_denied_once() {
    let fixture = Fixture::new("mcp-config-denied-once");
    fixture.worktree("issue-1");
    let source = fixture.repo.join("mcp.json");
    write(&source, "{\"mcpServers\":{}}\n");
    fixture.project_env("WORKER_MCP_CONFIG=\"mcp.json\"\n");
    let settings = fixture.settings(&["w5-1"]);
    let read = strings(&settings["sandbox"]["filesystem"]["denyRead"]);
    let path = source.display().to_string();
    let listed = read.iter().filter(|entry| **entry == path).count();
    assert_eq!(listed, 1, "{read:?}");
}

#[test]
fn an_inline_mcp_config_is_copied_as_it_is() {
    let fixture = Fixture::new("mcp-config-inline");
    fixture.worktree("issue-1");
    fixture.project_env("WORKER_MCP_CONFIG='{\"mcpServers\":{\"t\":{}}}'\n");
    fixture.settings(&["w5-1"]);
    assert_eq!(mcp_copy(&fixture), "{\"mcpServers\":{\"t\":{}}}");
}

#[test]
fn a_variable_the_mcp_config_names_is_hidden_from_sandboxed_commands() {
    let fixture = Fixture::new("mcp-env");
    fixture.worktree("issue-1");
    // Each field Claude Code expands, a default that names another variable, a name named twice,
    // and what is not hidden: a shell's own variables, and what is not expanded.
    let config = concat!(
        r#"{"mcpServers":{"#,
        r#""stdio":{"command":"${HOME}/bin/${SERVER_BIN}","#,
        r#""args":["--key=${API_KEY}","${ARG_KEY}","${PATH}:${XDG_DATA_HOME}","$BARE ${} ${1ST} ${OPEN"],"#,
        r#""env":{"TOKEN":"${TRACKER_TOKEN:-${FALLBACK_TOKEN}}","W":"${AGENT_WORKER}"}},"#,
        r#""http":{"url":"https://${MCP_HOST:-localhost}/mcp","#,
        r#""headers":{"Authorization":"Bearer ${API_KEY}"}}}}"#,
    );
    let hidden = [
        "API_KEY",
        "ARG_KEY",
        "FALLBACK_TOKEN",
        "MCP_HOST",
        "SERVER_BIN",
        "TRACKER_TOKEN",
    ]
    .map(|name| json!({"name": name, "mode": "deny"}));
    write(&fixture.repo.join("mcp.json"), config);
    for value in ["mcp.json", config] {
        fixture.project_env(&format!("WORKER_MCP_CONFIG='{value}'\n"));
        let settings = fixture.settings(&["w5-1"]);
        assert_eq!(settings["sandbox"]["credentials"]["envVars"], json!(hidden));
        assert_eq!(mcp_copy(&fixture), config);
    }
}

#[test]
fn a_lowercase_name_and_a_digit_inside_a_name_are_hidden_too() {
    let fixture = Fixture::new("mcp-env-chars");
    fixture.worktree("issue-1");
    // One name in an object inside an array, the other with an empty default.
    let config =
        r#"{"mcpServers":{"t":{"command":"x","args":[{"k":"${my_token}"},"${S3_KEY:-}"]}}}"#;
    fixture.project_env(&format!("WORKER_MCP_CONFIG='{config}'\n"));
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        settings["sandbox"]["credentials"]["envVars"],
        json!([
            {"name": "S3_KEY", "mode": "deny"},
            {"name": "my_token", "mode": "deny"},
        ])
    );
}

#[test]
fn an_mcp_config_naming_no_hidden_variable_adds_no_credentials_setting() {
    let fixture = Fixture::new("mcp-env-none");
    fixture.worktree("issue-1");
    // Every name that is never hidden.
    let command = "${HOME}${PATH}${USER}${LOGNAME}${SHELL}${TMPDIR}${PWD}${LANG}${TERM}\
                   ${XDG_CACHE_HOME}${AGENT_LEAD}/t";
    fixture.project_env(&format!(
        "WORKER_MCP_CONFIG='{{\"mcpServers\":{{\"t\":{{\"command\":\"{command}\"}}}}}}'\n"
    ));
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(settings["sandbox"]["credentials"], Value::Null);
}

#[test]
fn each_mcp_server_of_the_config_gets_an_ask_rule_and_no_config_gets_none() {
    let fixture = Fixture::new("mcp-ask");
    fixture.worktree("issue-1");
    assert_eq!(
        fixture.settings(&["w5-1"])["permissions"]["ask"],
        Value::Null
    );
    write(
        &fixture.repo.join("mcp.json"),
        "{\"mcpServers\":{\"tracker\":{},\"docs\":{}}}\n",
    );
    fixture.project_env("WORKER_MCP_CONFIG=\"mcp.json\"\n");
    let mut ask: Vec<String> = fixture.settings(&["w5-1"])["permissions"]["ask"]
        .as_array()
        .expect("an ask list")
        .iter()
        .map(|rule| rule.as_str().unwrap_or_default().to_owned())
        .collect();
    ask.sort();
    assert_eq!(
        ask,
        [
            "ListMcpResourcesTool",
            "ReadMcpResourceTool",
            "mcp__docs",
            "mcp__tracker"
        ]
    );
    fixture.project_env("WORKER_MCP_CONFIG='{\"mcpServers\":{\"t\":{}}}'\n");
    assert_eq!(
        fixture.settings(&["w5-1"])["permissions"]["ask"],
        json!(["mcp__t", "ListMcpResourcesTool", "ReadMcpResourceTool"])
    );
}

#[test]
fn an_mcp_config_the_ask_rules_cannot_name_stops_the_launch() {
    let fixture = Fixture::new("mcp-config-names");
    fixture.worktree("issue-1");
    for (config, named) in [
        (r#"{"mcpServers":{"my tracker":{}}}"#, "my tracker"),
        (r#"{"mcpServers":{"a.b":{}}}"#, "a.b"),
        (r#"{"mcpServers":{"a__b":{}}}"#, "a__b"),
        (r#"{"mcpServers":{"gh_":{}}}"#, "gh_"),
        (r#"{"mcpServers":{"_":{}}}"#, "\"_\""),
        (r#"{"mcpServers":{"":{}}}"#, "WORKER_MCP_CONFIG"),
        (r#"{"mcpServers":[]}"#, "mcpServers"),
        (r#"{"servers":{}}"#, "mcpServers"),
        (r#"{"mcpServers":"#, "mcpServers"),
    ] {
        fixture.project_env(&format!("WORKER_MCP_CONFIG='{config}'\n"));
        let out = fixture.launch(&["w5-1"]);
        assert_eq!(out.code, 2, "{config}: {}", out.text());
        assert!(out.text().contains(named), "{config}: {}", out.text());
        // Nothing is made before the refusal: no settings file for the worker.
        assert!(!fixture.work.join("launch/w5-1.settings.json").exists());
    }
    // The same through a config file, and with --queue under a cap: no queue line is left.
    write(
        &fixture.repo.join("bad.json"),
        "{\"mcpServers\":{\"gh_\":{}}}\n",
    );
    fixture.capped(1, 1);
    fixture.project_env("WORKER_CAP=1\nWORKER_MCP_CONFIG=\"bad.json\"\n");
    let out = fixture.launch(&["--queue", "w5-1"]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.text().contains("gh_"), "{}", out.text());
    assert!(!fixture.work.join("launch/queue.txt").exists());
    assert!(!fixture.work.join("launch/w5-1.settings.json").exists());
    for name in ["_a", "my-tracker_1"] {
        fixture.project_env(&format!(
            "WORKER_MCP_CONFIG='{{\"mcpServers\":{{\"{name}\":{{}}}}}}'\n"
        ));
        assert_eq!(
            fixture.settings(&["w5-1"])["permissions"]["ask"],
            json!([
                format!("mcp__{name}"),
                "ListMcpResourcesTool",
                "ReadMcpResourceTool"
            ])
        );
    }
}

#[test]
fn a_missing_mcp_config_file_stops_the_launch() {
    let fixture = Fixture::new("mcp-config-missing");
    fixture.worktree("issue-1");
    fixture.project_env("WORKER_MCP_CONFIG=\"absent.json\"\n");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.text().contains("WORKER_MCP_CONFIG"), "{}", out.text());
}

#[test]
fn the_projects_excluded_commands_reach_the_sandbox_settings() {
    let fixture = Fixture::new("excluded-commands");
    fixture.worktree("issue-1");
    fixture.project_env("WORKER_EXCLUDED_COMMANDS=\"docker:* watchman\"\n");
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        strings(&settings["sandbox"]["excludedCommands"]),
        ["docker:*", "watchman"]
    );
}

#[test]
fn the_prompt_is_filled_with_the_state_directory_the_worker_and_its_worktree() {
    let fixture = Fixture::new("prompt");
    fixture.worktree("issue-1-own");
    fixture.launch(&["w5-1"]);
    let prompt = fixture.record(&fixture.work.join("launch/w5-1.prompt.md"));
    for filled in [
        format!("{}/handoffs/<YYYY-MM-DD>-w5-1.md", fixture.work.display()),
        "Your issue is #1 (`gh issue view 1 -R acme/tool`)".to_owned(),
        "`.worktrees/issue-1-own`".to_owned(),
        format!("under a lead session named `{LEAD}`"),
        format!("whose sender is the session named `{LEAD}`"),
    ] {
        assert!(prompt.contains(&filled), "no {filled:?} in {prompt}");
    }
}

#[test]
fn an_unset_or_empty_lead_name_refuses_before_any_worktree_or_tmux_call() {
    let fixture = Fixture::new("lead-unset");
    let mut unset = fixture.command(&["w5-1"]);
    unset.env_remove("AGENT_LEAD");
    let mut empty = fixture.command(&["w5-1"]);
    empty.env("AGENT_LEAD", "");
    for mut command in [unset, empty] {
        let out = run(&mut command, "");
        refused(&fixture, &out);
        assert!(out.text().contains("AGENT_LEAD=<name>"), "{}", out.text());
    }
    assert!(fixture.tmux_log().is_empty(), "reached tmux");
    assert!(!Path::new(&fixture.tree("issue-1")).exists());
}

#[test]
fn a_lead_name_with_another_character_refuses_before_any_worktree_or_tmux_call() {
    let fixture = Fixture::new("lead-characters");
    for lead in [
        "a b", "a;b", "a/b", "a:b", "a`b", "$HOME", "@WORKER@", "a\n", "lé",
    ] {
        let out = run(fixture.command(&["w5-1"]).env("AGENT_LEAD", lead), "");
        assert_eq!(out.code, 2, "lead {lead:?}: {}", out.text());
        assert!(out.text().contains("AGENT_LEAD=<name>"), "{}", out.text());
        assert!(fixture.tmux_log().is_empty(), "lead {lead:?} reached tmux");
    }
    assert!(!Path::new(&fixture.tree("issue-1")).exists());
}

#[test]
fn the_prompt_keeps_no_unfilled_placeholder() {
    let fixture = Fixture::new("placeholders");
    fixture.launch(&["w5-1"]);
    let prompt = fixture.record(&fixture.work.join("launch/w5-1.prompt.md"));
    let placeholder = regex_lite::Regex::new("@[A-Z_]+@").expect("a valid pattern");
    assert!(
        !prompt.is_empty() && !placeholder.is_match(&prompt),
        "{prompt}"
    );
}

#[test]
fn the_prompt_has_the_worker_stamp_status_lines_in_utc() {
    // The lead's board compares STATUS times in UTC.
    assert!(PROMPT.contains("`date -u +'%Y-%m-%d %H:%M'`"), "{PROMPT}");
}

#[test]
fn the_prompt_merges_the_trunk_only_through_a_worker_merge_command() {
    // The trunk needs no up-to-date branch: a worker that merges it unasked fails on the paths
    // the sandbox protects and the lead then makes a merge nobody needed.
    for stale in ["committed, the trunk in", "bring it in with"] {
        assert!(!PROMPT.contains(stale), "{stale:?} in {PROMPT}");
    }
    for kept in [
        "merge it only by running, unchanged in your worktree, a `worker-merge` command the lead sends you",
        "Never run `git fetch origin` and `git merge origin/<trunk>` yourself",
        "`git diff origin/<trunk>...HEAD`",
        "stage none of them (no `git add -A`, no `git commit -a`), and ask the lead to install them",
        "Delete nothing under `.git`",
    ] {
        assert!(PROMPT.contains(kept), "no {kept:?} in {PROMPT}");
    }
}

#[test]
fn the_prompt_checks_the_issue_against_the_trunk_and_shapes_the_plan() {
    for kept in [
        "look up each path, symbol and config key the issue names at the trunk's commit, without fetching",
        "each name that moved, was renamed or is already fixed, with your recommendation",
        "a goal line",
        "at most five \"How\" bullets",
        "a table of changed files with rough line counts",
        "a table naming what proves each Done item",
        "the options rejected",
        "open questions",
    ] {
        assert!(PROMPT.contains(kept), "no {kept:?} in {PROMPT}");
    }
}

#[test]
fn the_worker_and_the_lead_take_their_hard_calls_to_a_stronger_subagent() {
    for (text, kept) in [
        (PROMPT, "before your plan, when a failure comes back twice and before you change approach, get a second opinion from one Agent call (`subagent_type: Plan`, `model: opus`)"),
        (PROMPT, "Skip this on Opus or stronger."),
        (SKILL, "Before you put a worker's plan to the user (§1), clear an audit (§5) or report a PR green (§7), get a second opinion: one Agent call with `subagent_type: Plan` and `model: fable`."),
        (SKILL, "Skip it when you already run on Fable."),
    ] {
        assert!(text.contains(kept), "no {kept:?} in {text}");
    }
}

#[test]
fn the_prompt_names_no_handoff_path_built_by_a_command_substitution() {
    // Claude Code cannot resolve a redirect target built with $(...), so even in the sandbox it
    // asks, and the worker's append would wait on a grant.
    assert!(!PROMPT.contains("handoffs/$("), "{PROMPT}");
}

#[test]
fn the_prompts_issue_comment_is_one_the_permission_hook_allows() {
    let fixture = Fixture::new("prompt-comment");
    fixture.launch(&["w5-1"]);
    let prompt = fixture.record(&fixture.work.join("launch/w5-1.prompt.md"));
    let command = "gh issue comment 1 -R acme/tool --body '<text>'";
    assert!(prompt.contains(&format!("`{command}`")), "{prompt}");
    let payload =
        json!({"tool_name": "Bash", "tool_input": {"command": command}, "cwd": fixture.repo});
    let out = run(
        hook("worker-permission")
            .env("AGENT_WORKER", "w5-1")
            .env("AGENT_GH_REPO", "acme/tool")
            .env("AGENT_WORK", &fixture.work),
        &payload.to_string(),
    );
    assert!(
        out.stdout.contains(r#""behavior":"allow""#),
        "{}",
        out.text()
    );
}

#[test]
fn the_prompts_pr_body_file_is_one_the_allow_rule_covers() {
    let fixture = Fixture::new("prompt-body");
    let settings = fixture.settings(&["w5-1"]);
    let prompt = fixture.record(&fixture.work.join("launch/w5-1.prompt.md"));
    let handoffs = format!("{}/handoffs", fixture.work.display());
    assert!(
        prompt.contains(&format!("`{handoffs}/w5-1-pr.md`")),
        "{prompt}"
    );
    assert_eq!(
        settings["permissions"]["allow"][0],
        json!(format!("Edit(/{handoffs}/**)"))
    );
}

#[test]
fn a_launch_gives_claude_a_first_message_naming_the_issue() {
    let fixture = Fixture::new("first-message");
    fixture.launch(&["w5-123"]);
    let args = fixture.claude_args();
    // Between two single-value options: after a variadic one such as --mcp-config, claude would
    // read the message as one more of its values.
    let head: Vec<&str> = args.iter().take(4).map(String::as_str).collect();
    assert!(
        matches!(
            head[..],
            ["--name", "w5-123", message, "--append-system-prompt-file"]
                if message.contains("issue #123:")
        ),
        "{args:?}"
    );
}

#[test]
fn a_set_tracker_tool_names_its_ticket_in_place_of_the_github_issue() {
    let fixture = Fixture::new("tracker-ticket");
    fixture.worktree("issue-123");
    fixture.project_env(
        "WORKER_TRACKER_TOOL=mcp__tracker__update_issue\nWORKER_TRACKER_ID_PREFIX=T-\n",
    );
    let out = fixture.launch(&["w5-123"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let args = fixture.claude_args();
    assert!(
        args.iter()
            .any(|arg| arg.starts_with("Start on ticket T-123:")),
        "{args:?}"
    );
    let prompt = fixture.record(&fixture.work.join("launch/w5-123.prompt.md"));
    for filled in [
        "Your issue is the tracker ticket `T-123`",
        "as ticket T-123 quoted whole",
        "only with `mcp__tracker__update_issue`, naming it `T-123`",
    ] {
        assert!(prompt.contains(filled), "no {filled:?} in {prompt}");
    }
    for gone in ["gh issue view 123", "gh issue comment 123"] {
        assert!(!prompt.contains(gone), "{gone:?} in {prompt}");
    }
    let set = format!(
        "-S {} set-option -w -t %7 @worker_title T-123",
        fixture.socket()
    );
    assert!(
        fixture.tmux_log().contains(&set),
        "{:?}",
        fixture.tmux_log()
    );
    assert_eq!(fixture.record(&fixture.root.join("gh.log")), "");
}

#[test]
fn no_workers_session_refuses_with_the_users_attach_line() {
    let fixture = Fixture::new("no-session");
    fixture.worktree("issue-1");
    let out = run(fixture.command(&["w5-1"]).env("TMUX_NO_SESSION", "1"), "");
    refused(&fixture, &out);
    let attach = format!("tmux -S {} new-session -A -s workers", fixture.socket());
    assert!(out.stderr.contains(&attach), "{}", out.stderr);
}

#[test]
fn no_workers_session_refuses_before_a_worktree_is_created() {
    let fixture = Fixture::new("no-session-first");
    let out = run(fixture.command(&["w5-1"]).env("TMUX_NO_SESSION", "1"), "");
    refused(&fixture, &out);
    assert!(!fixture.repo.join(".worktrees/issue-1").exists());
}

#[test]
fn an_open_window_of_that_name_refuses() {
    let fixture = Fixture::new("window-open");
    fixture.worktree("issue-1");
    write(&fixture.root.join("windows"), "w5-10\nw5-1\n");
    refused(&fixture, &fixture.launch(&["w5-1"]));
}

#[test]
fn a_window_whose_name_only_holds_the_workers_does_not_refuse() {
    let fixture = Fixture::new("window-other");
    fixture.worktree("issue-1");
    write(&fixture.root.join("windows"), "w5-10\nxw5-1\n");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_failed_new_window_sets_no_windows_option() {
    let fixture = Fixture::new("new-window-fail");
    fixture.worktree("issue-1");
    let out = run(fixture.command(&["w5-1"]).env("NEW_WINDOW_FAIL", "1"), "");
    refused(&fixture, &out);
    let log = fixture.tmux_log();
    assert!(
        !log.iter().any(|call| call.contains("@worker_pane")),
        "{log:?}"
    );
}

#[test]
fn a_pane_that_cannot_be_recorded_fails_the_launch() {
    let fixture = Fixture::new("set-fail");
    fixture.worktree("issue-1");
    let out = run(fixture.command(&["w5-1"]).env("SET_FAIL", "1"), "");
    assert_eq!(out.code, 1, "{}", out.text());
}

#[test]
fn a_name_that_is_not_handle_dash_issue_number_is_refused_before_any_tmux_call() {
    let fixture = Fixture::new("names");
    for name in [
        "lead", "--design", "-x-1", "w5", "w5-", "w5-xyz", "a.b-1", "a:b-1", "a b-1", "W5-1",
        "5w-1", "w5-01", "w5-1-foo", "w5-1\n",
    ] {
        let out = fixture.launch(&[name]);
        assert_eq!(out.code, 2, "name {name:?}: {}", out.text());
        assert!(fixture.tmux_log().is_empty(), "name {name:?} reached tmux");
    }
}

#[test]
fn an_extra_argument_that_names_resumes_or_moves_the_session_is_refused() {
    let fixture = Fixture::new("reserved");
    for extra in [
        &["--name", "lead"][..],
        &["--name=lead"],
        &["-n", "lead"],
        &["--resume", "lead"],
        &["-r"],
        &["--continue"],
        &["-c"],
        &["-pc"],
        &["--fork-session"],
        &["--session-id=550e8400-e29b-41d4-a716-446655440000"],
        &["--from-pr", "3"],
        &["--teleport"],
        &["--remote-control", "lead"],
        &["--remote-control-session-name-prefix", "lead"],
        &["--rc"],
        &["--cloud", "task"],
        &["--remote", "task"],
        &["--worktree", "x"],
        &["--tmux"],
        &["--mcp-config", "x.json"],
        &["--mcp-config=x.json"],
        &["-w"],
        &["--effort", "high", "/resume lead"],
        &["/rename a/b"],
    ] {
        let out = fixture.launch(&[&["w5-9"], extra].concat());
        assert_eq!(out.code, 2, "extra {extra:?}: {}", out.text());
        assert!(
            fixture.tmux_log().is_empty(),
            "extra {extra:?} reached tmux"
        );
    }
}

#[test]
fn a_path_among_the_extra_arguments_is_no_command() {
    let fixture = Fixture::new("slashes");
    fixture.worktree("issue-1");
    let out = fixture.launch(&["w5-1", "--debug-file", "/tmp/a/b.log"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_first_launch_creates_the_issues_worktree_on_its_branch_at_origins_trunk() {
    let fixture = Fixture::new("create");
    let out = fixture.launch(&["w5-3"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        (
            fixture.started_in(),
            git_stdout(&fixture.repo, &["rev-parse", "feature/issue-3"])
        ),
        (
            fixture.tree("issue-3"),
            git_stdout(&fixture.repo, &["rev-parse", "refs/remotes/origin/main"])
        )
    );
}

#[test]
fn a_first_launch_runs_no_install() {
    let fixture = Fixture::new("no-install");
    fixture.project_env("INSTALL_CMD=\"touch installed\"\n");
    let out = fixture.launch(&["w5-3"]);
    assert_eq!(
        (
            out.code,
            fixture.repo.join(".worktrees/issue-3/installed").exists()
        ),
        (0, false),
        "{}",
        out.text()
    );
}

#[test]
fn a_launch_creates_the_handoffs_directory_the_worker_writes() {
    let fixture = Fixture::new("handoffs-dir");
    let out = fixture.launch(&["w5-3"]);
    assert_eq!(
        (out.code, fixture.work.join("handoffs").is_dir()),
        (0, true),
        "{}",
        out.text()
    );
}

#[test]
fn a_launch_writes_a_placeholder_for_mains_stamp_and_leaves_one_that_is_there() {
    let fixture = Fixture::new("mains-stamp");
    let stamp = fixture.work.join("deps-stamp");
    let out = fixture.launch(&["w5-3"]);
    let made = std::fs::read_to_string(&stamp).unwrap_or_default();
    let mode = std::fs::metadata(&stamp).map(|meta| meta.permissions().mode() & 0o777);
    assert_eq!(
        (out.code, made.as_str(), mode.ok()),
        (0, "none\n", Some(0o600)),
        "{}",
        out.text()
    );
    std::fs::write(&stamp, "kept\n").expect("stamp");
    fixture.launch(&["w5-3"]);
    assert_eq!(std::fs::read_to_string(&stamp).expect("read"), "kept\n");
}

#[test]
fn a_launch_refuses_where_mains_stamp_cannot_be_made() {
    let fixture = Fixture::new("stamp-refused");
    for dir in ["handoffs", "launch", "private", "logs"] {
        std::fs::create_dir_all(fixture.work.join(dir)).expect("the state directory");
    }
    let mode = |mode| {
        std::fs::set_permissions(&fixture.work, std::fs::Permissions::from_mode(mode))
            .expect("chmod")
    };
    mode(0o555);
    let out = fixture.launch(&["w5-3"]);
    mode(0o755);
    assert!(
        out.code == 2 && out.stderr.contains("deps-stamp"),
        "{}",
        out.text()
    );
}

#[test]
fn a_relaunch_starts_in_the_worktree_the_first_launch_created() {
    let fixture = Fixture::new("relaunch-created");
    fixture.launch(&["w5-3"]);
    std::fs::remove_file(fixture.root.join("cwd")).expect("the first launch started claude");
    let out = fixture.launch(&["w5-3"]);
    assert_eq!(
        (out.code, fixture.started_in()),
        (0, fixture.tree("issue-3")),
        "{}",
        out.text()
    );
}

#[test]
fn sandboxed_bash_and_edits_in_the_worktree_run_without_a_prompt() {
    let fixture = Fixture::new("no-prompt-modes");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    // Without both, every Bash call and every edit would become a grant request.
    assert_eq!(
        [
            &settings["sandbox"]["autoAllowBashIfSandboxed"],
            &settings["permissions"]["defaultMode"]
        ],
        [&json!(true), &json!("acceptEdits")]
    );
}

#[test]
fn the_new_branch_takes_the_projects_prefix() {
    let fixture = Fixture::new("prefix");
    fixture.project_env("WORKTREE_BRANCH_PREFIX=wip\n");
    fixture.launch(&["w5-3"]);
    assert_eq!(
        git_stdout(
            Path::new(&fixture.tree("issue-3")),
            &["branch", "--show-current"]
        ),
        "wip/issue-3"
    );
}

#[test]
fn another_handle_on_the_same_issue_starts_in_that_issues_worktree() {
    let fixture = Fixture::new("other-handle");
    fixture.worktree("issue-1-own");
    fixture.launch(&["x9-1"]);
    assert_eq!(fixture.started_in(), fixture.tree("issue-1-own"));
}

#[test]
fn a_worktree_that_merely_holds_the_key_is_never_borrowed() {
    let fixture = Fixture::new("borrow");
    fixture.worktree("x9-issue-4-foo");
    let settings = fixture.settings(&["w5-4"]);
    let deny = strings(&settings["permissions"]["deny"]);
    let sibling = format!("Edit(/{}/**)", fixture.tree("x9-issue-4-foo"));
    assert_eq!(
        (fixture.started_in(), deny.contains(&sibling)),
        (fixture.tree("issue-4"), true)
    );
}

#[test]
fn the_key_matches_whole_dash_separated_parts_only() {
    let fixture = Fixture::new("parts");
    for dir in ["issue-60-x", "xissue-6-y"] {
        fixture.worktree(dir);
    }
    fixture.launch(&["w5-6"]);
    assert_eq!(fixture.started_in(), fixture.tree("issue-6"));
}

#[test]
fn the_first_suffixed_worktree_is_the_workers_own_and_the_others_stay_siblings() {
    let fixture = Fixture::new("suffixed");
    for dir in ["b1-issue-11-foo", "issue-11-baz", "issue-11-bar"] {
        fixture.worktree(dir);
    }
    let settings = fixture.settings(&["w5-11"]);
    let denied = |dir: &str| {
        let rule = format!("Edit(/{}/**)", fixture.tree(dir));
        strings(&settings["permissions"]["deny"]).contains(&rule)
    };
    assert_eq!(
        (
            fixture.started_in(),
            denied("issue-11-bar"),
            denied("issue-11-baz"),
            denied("b1-issue-11-foo")
        ),
        (fixture.tree("issue-11-bar"), false, true, true)
    );
}

#[test]
fn a_worktree_nested_under_a_suffixed_directory_is_not_the_workers_own() {
    let fixture = Fixture::new("nested");
    let nested = ".worktrees/issue-12-x/.worktrees/issue-13";
    git(
        &fixture.repo,
        &["worktree", "add", "-q", "-b", "b-13", nested],
    );
    fixture.launch(&["w5-12"]);
    assert_eq!(fixture.started_in(), fixture.tree("issue-12"));
}

#[test]
fn a_branch_without_a_worktree_refuses_and_creates_none() {
    let fixture = Fixture::new("orphan-branch");
    for (issue, branch) in [("5", "feature/issue-5"), ("8", "feature/issue-8-foo")] {
        git(&fixture.repo, &["branch", branch]);
        let out = fixture.launch(&[&format!("w5-{issue}")]);
        refused(&fixture, &out);
        assert!(out.stderr.contains("with no worktree"), "{}", out.stderr);
        assert!(!Path::new(&fixture.tree(&format!("issue-{issue}"))).exists());
    }
}

#[test]
fn a_branch_without_a_worktree_is_looked_for_under_the_projects_prefix() {
    let fixture = Fixture::new("orphan-prefix");
    fixture.project_env("WORKTREE_BRANCH_PREFIX=\"work\"\n");
    git(&fixture.repo, &["branch", "work/issue-5"]);
    let out = fixture.launch(&["w5-5"]);
    refused(&fixture, &out);
    assert!(
        out.stderr
            .contains("a work/issue-5 branch exists with no worktree"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_worktree_git_cannot_create_refuses() {
    let fixture = Fixture::new("create-fail");
    write(&fixture.repo.join(".worktrees/issue-3/f"), "taken\n");
    let out = fixture.launch(&["w5-3"]);
    refused(&fixture, &out);
}

#[test]
fn a_launch_from_a_worktree_creates_the_new_one_under_the_main_checkout() {
    let fixture = Fixture::new("create-from-worktree");
    fixture.worktree("issue-1");
    let out = run(
        fixture
            .command(&["w5-2"])
            .current_dir(fixture.tree("issue-1")),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.started_in(), fixture.tree("issue-2"));
}

#[test]
fn a_branch_of_a_longer_issue_number_does_not_refuse() {
    let fixture = Fixture::new("longer-branch");
    git(&fixture.repo, &["branch", "feature/issue-70"]);
    fixture.launch(&["w5-7"]);
    assert_eq!(fixture.started_in(), fixture.tree("issue-7"));
}

#[test]
fn a_start_directory_reached_through_a_link_refuses() {
    let fixture = Fixture::new("linked-start");
    let elsewhere = fixture.root.join("elsewhere").display().to_string();
    git(
        &fixture.repo,
        &["worktree", "add", "-q", "-b", "b-15", &elsewhere],
    );
    std::fs::create_dir_all(fixture.repo.join(".worktrees")).expect("create .worktrees");
    std::os::unix::fs::symlink(&elsewhere, fixture.tree("issue-15")).expect("plant the link");
    // git lists a worktree by this file, which a running worker can write.
    write(
        &fixture.repo.join(".git/worktrees/elsewhere/gitdir"),
        &format!("{}/.git\n", fixture.tree("issue-15")),
    );
    let out = fixture.launch(&["w5-15"]);
    refused(&fixture, &out);
    assert!(out.stderr.contains("through a link"), "{}", out.stderr);
    assert!(
        !Path::new(&elsewhere).join(".claude").exists(),
        "wrote through the link"
    );
}

#[test]
fn a_checkout_with_no_worktree_yet_denies_only_the_guarded_paths() {
    let fixture = Fixture::new("no-worktrees");
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        strings(&settings["sandbox"]["filesystem"]["denyWrite"]),
        sorted(fixture.guarded("issue-1"))
    );
}

#[test]
fn an_unreadable_template_refuses_and_names_the_file() {
    let fixture = Fixture::new("no-template");
    fixture.worktree("issue-1");
    let path = fixture.repo.join(".claude/worker/worker-settings.json");
    std::fs::remove_file(&path).expect("remove the template");
    std::fs::create_dir(&path).expect("a directory in its place");
    let out = fixture.launch(&["w5-1"]);
    refused(&fixture, &out);
    assert!(
        out.stderr.contains(".claude/worker/worker-settings.json"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_template_key_the_launcher_does_not_expect_refuses_and_creates_nothing() {
    let fixture = Fixture::new("template-key");
    let path = fixture.repo.join(".claude/worker/worker-settings.json");
    let created = |fixture: &Fixture| {
        fixture.repo.join(".worktrees/issue-1").exists() || fixture.work.join("launch").exists()
    };
    for key in ["hooks", "apiKeyHelper", "statusLine", "permisions"] {
        let mut settings: Value = serde_json::from_str(SETTINGS).expect("the template is JSON");
        settings[key] = json!({});
        write(&path, &settings.to_string());
        let out = fixture.launch(&["w5-1"]);
        refused(&fixture, &out);
        let named = format!("worker-settings.json: `{key}`");
        assert!(out.stderr.contains(&named), "{}", out.stderr);
        assert!(!created(&fixture), "{key}");
    }

    write(&path, "[]");
    let out = fixture.launch(&["w5-1"]);
    refused(&fixture, &out);
    assert!(
        out.stderr.contains("worker-settings.json: invalid type"),
        "{}",
        out.stderr
    );
    assert!(!created(&fixture));

    // At the cap, the one place a queue line is written.
    write(&path, r#"{"hooks": {}}"#);
    fixture.capped(1, 1);
    let out = fixture.launch(&["--queue", "w5-1"]);
    refused(&fixture, &out);
    let named = "worker-settings.json: `hooks`";
    assert!(out.stderr.contains(named), "{}", out.stderr);
    assert_eq!(fixture.queue(), "");
    assert!(!created(&fixture));
}

#[test]
fn the_templates_come_from_the_main_checkout_when_launched_from_a_worktree() {
    let fixture = Fixture::new("from-worktree");
    fixture.worktree("issue-1");
    write(
        &fixture
            .repo
            .join(".worktrees/issue-1/.claude/worker/worker-settings.json"),
        "{}",
    );
    let out = run(
        fixture
            .command(&["w5-1"])
            .current_dir(fixture.tree("issue-1")),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    let file = fixture.work.join("launch/w5-1.settings.json");
    let settings: Value = serde_json::from_str(&fixture.record(&file)).expect("settings JSON");
    assert_eq!(settings["sandbox"]["enabled"], true);
}

#[test]
fn the_state_directory_defaults_to_one_under_home_named_after_the_checkout() {
    let fixture = Fixture::new("default-state");
    fixture.worktree("issue-1");
    run(fixture.command(&["w5-1"]).env_remove("AGENT_WORK"), "");
    assert_eq!(
        fixture.tmux_log().first(),
        Some(&format!(
            "-S {}/home/.agent-work/repo/tmux.sock list-windows -t =workers -F #W",
            fixture.root.display()
        ))
    );
}

#[test]
fn a_launch_loads_the_filled_bindings_into_the_workers_server() {
    let fixture = Fixture::new("bind");
    fixture.worktree("issue-1");
    fixture.launch(&["w5-1"]);
    let file = fixture.work.join("launch/workers.tmux.conf");
    let want = BINDINGS
        .replace("@AGENT_WORK@", &fixture.work.display().to_string())
        .replace("@CLAUDE_HOOKS@", &exe());
    let load = format!("-S {} source-file {}", fixture.socket(), file.display());
    assert_eq!(
        (fixture.record(&file), fixture.tmux_log().contains(&load)),
        (want, true)
    );
}

#[test]
fn the_bindings_template_leaves_no_placeholder_unfilled() {
    let filled = BINDINGS
        .replace("@AGENT_WORK@", "")
        .replace("@CLAUDE_HOOKS@", "");
    // A tmux user option such as `@worker_line` is lowercase, with no closing `@`.
    let placeholder = regex_lite::Regex::new("@[A-Z_]+@").expect("the pattern");
    assert!(placeholder.is_match("#{@worker_line} '@FOO@'"));
    assert!(!placeholder.is_match(&filled), "{filled}");
}

#[test]
fn opening_the_window_tree_runs_no_command() {
    let binding = BINDINGS
        .lines()
        .find(|line| line.starts_with("bind-key w "))
        .expect("the w binding");
    // `#(...)` is the one way a format runs a command.
    assert!(
        binding.contains(" choose-tree ") && !binding.contains("#("),
        "{binding}"
    );
}

#[test]
fn bindings_that_cannot_load_warn_and_the_launch_succeeds() {
    for case in ["source-fails", "no-template"] {
        let fixture = Fixture::new(case);
        fixture.worktree("issue-1");
        let mut command = fixture.command(&["w5-1"]);
        match case {
            "source-fails" => {
                command.env("SOURCE_FAIL", "1");
            }
            _ => {
                let template = fixture.repo.join(".claude/worker/workers.tmux.conf");
                // A missing file falls back to the built-in, so only an unreadable one fails.
                std::fs::remove_file(&template).expect("remove the template");
                std::fs::create_dir(template).expect("a directory in its place");
            }
        }
        let out = run(&mut command, "");
        let loaded = fixture
            .tmux_log()
            .iter()
            .any(|call| call.contains(" source-file "));
        assert_eq!(
            (
                out.code,
                out.stderr.contains("no state badges or keys"),
                loaded
            ),
            (0, true, case == "source-fails"),
            "{case}: {}",
            out.text()
        );
    }
}

#[test]
fn a_state_directory_no_shell_or_format_can_take_gets_no_bindings() {
    for (n, letter) in "'#$\";`\\%".chars().enumerate() {
        let fixture = Fixture::new(&format!("unsafe-{n}"));
        fixture.worktree("issue-1");
        let work = fixture.root.join(format!("wo{letter}rk"));
        let out = run(fixture.command(&["w5-1"]).env("AGENT_WORK", work), "");
        let loaded = fixture
            .tmux_log()
            .iter()
            .any(|call| call.contains(" source-file "));
        assert_eq!(
            (
                out.code,
                out.stderr.contains("no state badges or keys"),
                loaded
            ),
            (0, true, false),
            "{letter}: {}",
            out.text()
        );
    }
}

#[test]
fn a_state_directory_with_a_space_still_gets_the_bindings() {
    let fixture = Fixture::new("bind-space");
    fixture.worktree("issue-1");
    let work = fixture.root.join("wo rk");
    let out = run(fixture.command(&["w5-1"]).env("AGENT_WORK", &work), "");
    let filled = fixture.record(&work.join("launch/workers.tmux.conf"));
    let quoted = format!("AGENT_WORK='{}'", work.display());
    assert!(filled.contains(&quoted), "{}{filled}", out.text());
}

#[test]
fn a_real_tmux_takes_the_status_line_and_the_prefix_keys() {
    let mut fixture = Fixture::new("keys");
    // The one character a path may hold that a shell would split on.
    fixture.work = fixture.root.join("wo rk");
    fixture.worktree("issue-1");
    let records = fixture.root.display().to_string();
    executable(
        &fixture.root.join("stay/claude"),
        &format!("{}exec sleep 60\n", CLAUDE.replace("$FAKE", &records)),
    );
    let path = path_with(&[&fixture.root.join("stay")]);
    std::fs::create_dir_all(&fixture.work).expect("create the state directory");
    let Some(server) = TmuxServer::start(&fixture.work.join("tmux.sock"), &path) else {
        return;
    };
    // A title tmux would restyle the row with, were it to expand the kept line again.
    write(
        &fixture.root.join("title.json"),
        r##"{"title":"Fix #12 #[bg=red]"}"##,
    );
    let out = run(fixture.command(&["w5-1"]).env("PATH", &path), "");
    assert!(!out.stderr.contains("no state badges"), "{}", out.text());
    let shown = server.tmux(&["show-options", "-gwv", "window-status-format"]);
    assert!(
        shown.contains(&format!("'{}' worker-tmux badge '#{{window_id}}'", exe())),
        "{shown}"
    );
    let keys = server.tmux(&["list-keys", "-T", "prefix"]);
    // Stock tmux binds `w` to choose-tree too, so each command is looked for on its own key.
    for (key, command) in [
        ("j", "worker-tmux menu"),
        ("a", "worker-tmux next"),
        ("Tab", "last-window"),
        // A `#()` job in the tree would show nothing until its next opening.
        ("w", "#{@worker_line}"),
    ] {
        let bound = keys
            .lines()
            .any(|line| line.split_whitespace().nth(3) == Some(key) && line.contains(command));
        assert!(bound, "{key} {command}: {keys}");
    }
    // Run the status line's own job as the server would, once tmux has filled the window in.
    let job = shown
        .split_once("#(")
        .and_then(|(_, rest)| rest.rsplit_once(')'))
        .map_or("", |(job, _)| job);
    let id = server.tmux(&[
        "display-message",
        "-p",
        "-t",
        "=workers:=w5-1",
        "#{window_id}",
    ]);
    // The test's own process stands in for the worker's session, so it counts as live.
    write(
        &fixture.root.join("home/.claude/sessions/1.json"),
        &serde_json::json!({"name": "w5-1", "pid": std::process::id(), "status": "idle"})
            .to_string(),
    );
    let badge = run(
        Command::new("sh")
            .arg("-c")
            .arg(job.replace("#{window_id}", &id))
            .env("HOME", fixture.root.join("home"))
            .env_remove("CLAUDE_CONFIG_DIR"),
        "",
    );
    let kept = server.tmux(&["show-options", "-wqv", "-t", &id, "@worker_line"]);
    assert_eq!(
        (
            badge.stdout.contains(" idle "),
            kept.contains(" idle "),
            kept.ends_with("  Fix ##12 ##[bg=red]")
        ),
        (true, true, true),
        "{job}: {kept} {}",
        badge.text()
    );
    // The tree's own format, as tmux fills it in for the worker's window.
    let format = BINDINGS
        .lines()
        .find_map(|line| line.strip_prefix("bind-key w choose-tree -Zw -F \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .expect("the w binding");
    let window = server.tmux(&["display-message", "-p", "-t", "=workers:=w5-1", format]);
    assert!(
        window.starts_with("w5-1") && window.ends_with(&kept),
        "{window}"
    );
}

#[test]
fn a_launch_keeps_the_issues_title_on_the_window() {
    let fixture = Fixture::new("title");
    fixture.worktree("issue-1");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let set = format!(
        "-S {} set-option -w -t %7 @worker_title Fix the thing",
        fixture.socket()
    );
    assert!(
        fixture.tmux_log().contains(&set),
        "{:?}",
        fixture.tmux_log()
    );
    assert_eq!(
        fixture.record(&fixture.root.join("gh.log")),
        "issue view 1 -R acme/tool --json title\n"
    );
}

#[test]
fn the_title_read_holds_gits_directories_to_the_main_checkout() {
    let fixture = Fixture::new("title-pin");
    fixture.worktree("issue-1");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let repo = fixture.repo.canonicalize().expect("resolve the repository");
    let git_dir = repo.join(".git");
    assert_eq!(
        fixture.record(&fixture.root.join("gh.env")),
        format!(
            "{}\n{}\n{}\n",
            git_dir.display(),
            git_dir.display(),
            repo.display()
        )
    );
}

#[test]
fn a_commondir_planted_by_the_live_worker_stops_the_title_read() {
    let fixture = Fixture::new("title-planted");
    fixture.worktree("issue-1");
    executable(
        &fixture.root.join("bin/claude"),
        &format!("{CLAUDE}\nprintf . > \"$FAKE/repo/.git/commondir\"\n"),
    );
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stderr.contains("no issue title"), "{}", out.text());
    assert_eq!(fixture.record(&fixture.root.join("gh.log")), "");
}

#[test]
fn a_title_that_cannot_be_read_warns_and_the_launch_succeeds() {
    let fixture = Fixture::new("no-title");
    fixture.worktree("issue-1");
    std::fs::remove_file(fixture.root.join("title.json")).expect("remove the title");
    let out = fixture.launch(&["w5-1"]);
    let set = fixture
        .tmux_log()
        .iter()
        .any(|call| call.contains("@worker_title"));
    assert_eq!(
        (out.code, out.stderr.contains("no issue title"), set),
        (0, true, false),
        "{}",
        out.text()
    );
}

#[test]
fn a_title_read_that_never_answers_is_given_up_and_the_launch_succeeds() {
    let fixture = Fixture::new("title-hang");
    fixture.worktree("issue-1");
    // `exec`, so the kill leaves no `sleep` running. The stub names its pid, so the test can
    // see that it ran. "no answer in 5s" is said only by the launch giving up on a live stub
    // after TITLE_WAIT, so it pins the limit without timing a run that load can slow.
    executable(
        &fixture.root.join("bin/gh"),
        "#!/bin/sh\necho $$ > \"$FAKE/gh-pid\"\nexec sleep 60\n",
    );
    let out = fixture.launch(&["w5-1"]);
    let ran = !fixture
        .record(&fixture.root.join("gh-pid"))
        .trim()
        .is_empty();
    let set = fixture
        .tmux_log()
        .iter()
        .any(|call| call.contains("@worker_title"));
    assert_eq!(
        (
            out.code,
            out.stderr.contains("no issue title"),
            out.stderr.contains("no answer in 5s"),
            set,
            ran
        ),
        (0, true, true, false, true),
        "{}",
        out.text()
    );
}

#[test]
fn the_title_is_read_after_the_bindings_load_and_the_launch_is_reported() {
    let fixture = Fixture::new("title-last");
    fixture.worktree("issue-1");
    executable(
        &fixture.root.join("bin/gh"),
        "#!/bin/sh\ncat \"$FAKE/tmux.log\" \"$FAKE/out\" > \"$FAKE/at-gh\"\ncat \"$FAKE/title.json\"\n",
    );
    let stdout = std::fs::File::create(fixture.root.join("out")).expect("create the output file");
    let status = common::spawning(|| fixture.command(&["w5-1"]).stdout(stdout).status())
        .expect("run the launch");
    let seen = fixture.record(&fixture.root.join("at-gh"));
    assert_eq!(
        (
            status.success(),
            seen.contains(" source-file "),
            seen.contains("w5-1: started in ")
        ),
        (true, true, true),
        "{seen}"
    );
}

#[test]
fn a_real_tmux_opens_the_window_in_the_worktree_and_records_claudes_pane() {
    let fixture = Fixture::new("real");
    fixture.worktree("issue-1");
    // The fake claude stays up, as the real one does: a window closes with its command.
    // Its records go to a path written into it: a window takes the server's environment.
    let records = fixture.root.display().to_string();
    executable(
        &fixture.root.join("stay/claude"),
        &format!("{}exec sleep 60\n", CLAUDE.replace("$FAKE", &records)),
    );
    let path = path_with(&[&fixture.root.join("stay")]);
    std::fs::create_dir_all(&fixture.work).expect("create the state directory");
    let Some(server) = TmuxServer::start(&fixture.work.join("tmux.sock"), &path) else {
        return;
    };
    let out = run(fixture.command(&["w5-1"]).env("PATH", &path), "");
    assert_eq!(out.code, 0, "{}", out.text());
    let args = wait_for_line(&fixture.root.join("claude.args"));
    let env = fixture.record(&fixture.root.join("env"));
    let window = "=workers:=w5-1";
    assert_eq!(
        (
            fixture.started_in(),
            env.lines().next(),
            args.lines().next(),
            server.tmux(&["show-options", "-wqv", "-t", window, "@worker_pane"])
        ),
        (
            fixture.tree("issue-1"),
            Some("w5-1"),
            Some("--name"),
            server.tmux(&["display-message", "-p", "-t", window, "#{pane_id}"])
        )
    );
}

#[test]
fn a_claude_that_exits_at_once_fails_the_launch_with_what_it_printed() {
    let fixture = Fixture::new("real-exit");
    fixture.worktree("issue-1");
    executable(
        &fixture.root.join("quit/claude"),
        "#!/bin/sh\necho 'error: unknown option'\nexit 1\n",
    );
    let path = path_with(&[&fixture.root.join("quit")]);
    std::fs::create_dir_all(&fixture.work).expect("create the state directory");
    let Some(server) = TmuxServer::start(&fixture.work.join("tmux.sock"), &path) else {
        return;
    };
    let out = run(fixture.command(&["w5-1"]).env("PATH", &path), "");
    assert_eq!(
        (
            out.code,
            out.stderr.contains("error: unknown option"),
            server.tmux(&["list-windows", "-t", "=workers", "-F", "#W"])
        ),
        (1, true, server.tmux(&["display-message", "-p", "#W"])),
        "{}",
        out.text()
    );
}

#[test]
fn a_real_tmux_closes_the_window_of_a_claude_that_exits_after_the_launch() {
    let fixture = Fixture::new("real-later");
    fixture.worktree("issue-1");
    // Claude exits on this file, not after a time: on a loaded machine it would exit before the
    // launch is done with the window, which then never closes.
    let exit = fixture.root.join("exit");
    let waits = format!(
        "#!/bin/sh\nwhile [ ! -e '{}' ]; do sleep 0.1; done\n",
        exit.display()
    );
    executable(&fixture.root.join("later/claude"), &waits);
    let path = path_with(&[&fixture.root.join("later")]);
    std::fs::create_dir_all(&fixture.work).expect("create the state directory");
    let Some(server) = TmuxServer::start(&fixture.work.join("tmux.sock"), &path) else {
        return;
    };
    let out = run(fixture.command(&["w5-1"]).env("PATH", &path), "");
    assert_eq!(out.code, 0, "{}", out.text());
    let windows = || server.tmux(&["list-windows", "-t", "=workers", "-F", "#W"]);
    std::fs::write(&exit, "").expect("let claude exit");
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(120) {
        if !windows().lines().any(|window| window == "w5-1") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(windows(), server.tmux(&["display-message", "-p", "#W"]));
}

#[test]
fn a_real_tmux_passes_an_extra_argument_ending_in_a_semicolon_to_claude_as_it_is() {
    let fixture = Fixture::new("real-semi");
    fixture.worktree("issue-1");
    let records = fixture.root.display().to_string();
    executable(
        &fixture.root.join("stay/claude"),
        &format!("{}exec sleep 60\n", CLAUDE.replace("$FAKE", &records)),
    );
    let path = path_with(&[&fixture.root.join("stay")]);
    std::fs::create_dir_all(&fixture.work).expect("create the state directory");
    let Some(server) = TmuxServer::start(&fixture.work.join("tmux.sock"), &path) else {
        return;
    };
    let out = run(
        fixture
            .command(&["w5-1", "fix it;", "kill-server"])
            .env("PATH", &path),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    let args = wait_for_line(&fixture.root.join("claude.args"));
    let tail: Vec<&str> = args.lines().rev().take(2).collect();
    assert_eq!(
        (
            tail,
            server.tmux(&["display-message", "-p", "-t", "=workers:=w5-1", "#W"])
        ),
        (vec!["kill-server", "fix it;"], "w5-1".to_owned())
    );
}

/// The value that follows each `flag` among the arguments the fake claude got.
fn passed(fixture: &Fixture, flag: &str) -> Vec<String> {
    let args = fixture.claude_args();
    let named = |pair: &[String]| (pair[0] == flag).then(|| pair[1].clone());
    args.windows(2).filter_map(named).collect()
}

#[test]
fn a_worker_loads_no_lead_mod() {
    let fixture = Fixture::new("no-lead-mod");
    let manifest = "plugins/lead-board/.claude-plugin/plugin.json";
    write(&fixture.repo.join(manifest), "{}\n");
    assert_eq!(fixture.launch(&["w5-123"]).code, 0);
    let args = fixture.claude_args();
    assert!(args.contains(&"--name".to_owned()), "{args:?}");
    assert!(
        !args.iter().any(|arg| arg.contains("lead-board")),
        "{args:?}"
    );
}

#[test]
fn a_guards_plugins_worker_template_wins_over_the_built_in_one_not_over_the_checkouts() {
    let prompt = |fixture: &Fixture| {
        write(
            &fixture.repo.join("plugins/guards/worker/worker-prompt.md"),
            "GUARDS PROMPT\n",
        );
        fixture.settings(&["w5-1"]);
        written(fixture, "w5-1.prompt.md")
    };
    let both = Fixture::new("guards-template-both");
    assert!(!prompt(&both).contains("GUARDS PROMPT"));
    let guards = Fixture::new("guards-template");
    std::fs::remove_dir_all(guards.repo.join(".claude/worker")).expect("remove the templates");
    assert!(prompt(&guards).contains("GUARDS PROMPT"));
    // `template-sync` puts plugins/ under vendor/ in a project made from the template.
    let vendored = Fixture::new("guards-template-vendored");
    std::fs::remove_dir_all(vendored.repo.join(".claude/worker")).expect("remove the templates");
    write(
        &vendored
            .repo
            .join("vendor/claude-code-config/plugins/guards/worker/worker-prompt.md"),
        "VENDORED PROMPT\n",
    );
    vendored.settings(&["w5-1"]);
    assert!(written(&vendored, "w5-1.prompt.md").contains("VENDORED PROMPT"));
}

#[test]
fn a_worker_runs_sonnet_and_no_advisor_unless_told_otherwise() {
    let fixture = Fixture::new("model-default");
    assert_eq!(fixture.launch(&["w5-123"]).code, 0);
    assert_eq!(passed(&fixture, "--model"), ["sonnet"]);
    assert_eq!(passed(&fixture, "--advisor"), [""; 0]);
}

#[test]
fn an_unrelated_extra_argument_keeps_the_default_model() {
    let fixture = Fixture::new("model-unrelated");
    assert_eq!(fixture.launch(&["w5-123", "--effort", "high"]).code, 0);
    assert_eq!(passed(&fixture, "--model"), ["sonnet"]);
}

#[test]
fn the_project_profile_names_the_default_worker_model() {
    let fixture = Fixture::new("model-profile");
    fixture.project_env("WORKER_MODEL=haiku\n");
    assert_eq!(fixture.launch(&["w5-123"]).code, 0);
    assert_eq!(passed(&fixture, "--model"), ["haiku"]);
}

#[test]
fn a_model_among_the_extra_arguments_replaces_the_default() {
    let fixture = Fixture::new("model-extra");
    assert_eq!(fixture.launch(&["w5-123", "--model", "opus"]).code, 0);
    assert_eq!(passed(&fixture, "--model"), ["opus"]);
}

#[test]
fn worktree_config_on_refuses_before_any_tmux_call() {
    let fixture = Fixture::new("worktree-config");
    git(
        &fixture.repo,
        &["config", "extensions.worktreeConfig", "true"],
    );
    let out = fixture.launch(&["w5-1"]);
    refused(&fixture, &out);
    assert!(
        out.stderr.contains("extensions.worktreeConfig is on"),
        "{}",
        out.text()
    );
    assert!(fixture.tmux_log().is_empty(), "the launch reached tmux");
}

#[test]
fn queue_at_the_cap_appends_the_launch_and_starts_nothing() {
    let fixture = Fixture::new("queue-full");
    fixture.capped(1, 1);
    fixture.enqueue("[\"w5-2\"]\n");
    let out = fixture.launch(&["--queue", "w5-1", "--add-dir", "two words;"]);
    let queue = "[\"w5-2\"]\n[\"w5-1\",\"--add-dir\",\"two words;\"]\n";
    assert_eq!(
        (out.code, fixture.started(), fixture.queue()),
        (0, vec![], queue.to_owned()),
        "{}",
        out.text()
    );
    // The worktree is made at queue time, as a direct launch would make it.
    assert!(Path::new(&fixture.tree("issue-1")).is_dir());
}

#[test]
fn queue_under_the_cap_starts_the_launch() {
    let fixture = Fixture::new("queue-free");
    fixture.capped(2, 1);
    fixture.enqueue("[\"w5-2\"]\n");
    let out = fixture.launch(&["--queue", "w5-1"]);
    assert_eq!(
        (out.code, fixture.started(), fixture.queue()),
        (0, vec!["w5-1".to_owned()], "[\"w5-2\"]\n".to_owned()),
        "{}",
        out.text()
    );
    assert!(!fixture.claude_args().contains(&"--queue".to_owned()));
}

#[test]
fn queue_with_an_empty_cap_starts_the_launch() {
    let fixture = Fixture::new("queue-uncapped");
    fixture.capped(0, 3);
    fixture.project_env("WORKER_CAP=\"\"\n");
    let out = fixture.launch(&["--queue", "w5-1"]);
    assert_eq!(
        (out.code, fixture.started()),
        (0, vec!["w5-1".to_owned()]),
        "{}",
        out.text()
    );
}

#[test]
fn a_direct_launch_ignores_the_cap() {
    let fixture = Fixture::new("direct-capped");
    fixture.capped(1, 1);
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(
        (out.code, fixture.started()),
        (0, vec!["w5-1".to_owned()]),
        "{}",
        out.text()
    );
}

#[test]
fn a_cap_that_is_no_number_refuses_before_creating_a_worktree() {
    let fixture = Fixture::new("queue-bad-cap");
    fixture.project_env("WORKER_CAP=two\n");
    let out = fixture.launch(&["--queue", "w5-1"]);
    refused(&fixture, &out);
    assert!(out.stderr.contains("WORKER_CAP"), "{}", out.stderr);
    assert!(!Path::new(&fixture.tree("issue-1")).exists());
}

#[test]
fn a_queued_launch_is_checked_as_a_direct_one_is() {
    let fixture = Fixture::new("queue-checks");
    fixture.capped(1, 1);
    fixture.worktree("issue-1");
    let reserved = fixture.launch(&["--queue", "w5-1", "--resume"]);
    refused(&fixture, &reserved);
    assert!(
        reserved.stderr.contains("(got '--resume')"),
        "{}",
        reserved.stderr
    );
    let copy = PathBuf::from(fixture.tree("issue-1")).join(".claude/bin/claude-hooks");
    std::fs::remove_file(&copy).expect("remove the copy");
    symlink(fixture.root.join("outside"), &copy).expect("plant the link");
    let linked = fixture.launch(&["--queue", "w5-1"]);
    refused(&fixture, &linked);
    assert!(linked.stderr.contains("is a link"), "{}", linked.stderr);
    assert_eq!(fixture.queue(), "");
    assert!(!fixture.root.join("outside").exists());
    executable(&fixture.root.join("outside"), "#!/bin/sh\n");
    std::fs::rename(fixture.root.join("outside"), &copy).expect("a stale copy");
    let stale = fixture.launch(&["--queue", "w5-1"]);
    assert_eq!(stale.code, 0, "{}", stale.text());
    assert_refreshed(&copy);
    assert_eq!(fixture.queue(), "[\"w5-1\"]\n");
}

#[test]
fn a_worker_already_queued_is_refused_even_under_the_cap() {
    let fixture = Fixture::new("queue-twice");
    let queue = "[\"w5-1\",\"--model\",\"opus\"]\n";
    fixture.enqueue(queue);
    let out = fixture.launch(&["--queue", "w5-1"]);
    refused(&fixture, &out);
    assert!(out.stderr.contains("already queued"), "{}", out.stderr);
    assert_eq!(fixture.queue(), queue);
}

#[test]
fn a_tick_that_frees_one_slot_starts_the_oldest_launch_alone() {
    let fixture = Fixture::new("tick-one");
    fixture.capped(2, 1);
    fixture.worktree("issue-1");
    fixture.worktree("issue-2");
    fixture.enqueue("[\"w5-2\",\"--add-dir\",\"two words\"]\n[\"w5-1\"]\n");
    let out = fixture.tick();
    assert_eq!(
        (out.code, fixture.started(), fixture.queue()),
        (0, vec!["w5-2".to_owned()], "[\"w5-1\"]\n".to_owned()),
        "{}",
        out.text()
    );
    assert!(fixture.claude_args().contains(&"two words".to_owned()));
}

#[test]
fn a_tick_counts_only_the_live_panes_the_launcher_recorded() {
    let fixture = Fixture::new("tick-count");
    fixture.project_env("WORKER_CAP=1\n");
    // The user's own pane, the pane beside one that has gone, and a dead worker pane.
    write(&fixture.root.join("panes"), "%1  0\n%3 %2 0\n%4 %4 1\n");
    fixture.worktree("issue-1");
    fixture.worktree("issue-2");
    fixture.enqueue("[\"w5-1\"]\n[\"w5-2\"]\n");
    let out = fixture.tick();
    assert_eq!(
        (out.code, fixture.started()),
        (0, vec!["w5-1".to_owned()]),
        "{}",
        out.text()
    );
}

#[test]
fn a_given_title_lands_on_the_window_with_no_tracker_read_and_is_no_claude_argument() {
    let fixture = Fixture::new("title-given");
    fixture.capped(2, 0);
    // A title that opens like a command is the launcher's, not claude's.
    let out = fixture.launch(&["--queue", "w5-1", "--title", "/tmp is full;"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let set = format!(
        "-S {} set-option -w -t %7 @worker_title /tmp is full",
        fixture.socket()
    );
    assert!(
        fixture.tmux_log().contains(&set),
        "{:?}",
        fixture.tmux_log()
    );
    assert_eq!(fixture.record(&fixture.root.join("gh.log")), "");
    let args = fixture.claude_args();
    assert!(
        !args
            .iter()
            .any(|arg| arg == "--title" || arg == "/tmp is full;"),
        "{args:?}"
    );
}

#[test]
fn a_queued_launch_keeps_its_title_for_the_tick() {
    let fixture = Fixture::new("title-queued");
    fixture.capped(1, 1);
    let out = fixture.launch(&["--queue", "w5-1", "--title", "Fix T-1"]);
    assert_eq!(
        (out.code, fixture.queue().as_str()),
        (0, "[\"w5-1\",\"--title\",\"Fix T-1\"]\n"),
        "{}",
        out.text()
    );
}

#[test]
fn a_title_with_no_text_refuses_before_any_worktree() {
    let fixture = Fixture::new("title-bare");
    let out = fixture.launch(&["w5-1", "--title"]);
    refused(&fixture, &out);
    assert!(out.stderr.contains("--title"), "{}", out.stderr);
    assert!(!Path::new(&fixture.tree("issue-1")).exists());
}

#[test]
fn a_tick_with_nothing_queued_does_nothing() {
    let fixture = Fixture::new("tick-empty");
    let out = fixture.tick();
    assert_eq!(
        (out.code, out.stdout.as_str(), fixture.tmux_log()),
        (0, "launch-tick: nothing queued\n", vec![]),
        "{}",
        out.text()
    );
}

#[test]
fn a_tick_at_the_cap_leaves_the_queue_as_it_is() {
    let fixture = Fixture::new("tick-full");
    fixture.capped(1, 1);
    fixture.worktree("issue-1");
    fixture.enqueue("[\"w5-1\"]\n");
    let out = fixture.tick();
    assert_eq!(
        (out.code, fixture.started(), fixture.queue()),
        (0, vec![], "[\"w5-1\"]\n".to_owned()),
        "{}",
        out.text()
    );
    let held = "1 workers run and the cap is 1; 1 queued";
    assert!(out.stdout.contains(held), "{}", out.text());
}

#[test]
fn a_tick_drops_a_launch_whose_worktree_is_gone_and_starts_the_next() {
    let fixture = Fixture::new("tick-gone");
    for dir in ["issue-1", "issue-2", "issue-3"] {
        fixture.worktree(dir);
    }
    // Removed with its branch, so a direct launch would create it again.
    git(
        &fixture.repo,
        &["worktree", "remove", "--force", ".worktrees/issue-1"],
    );
    git(&fixture.repo, &["branch", "-qD", "b-issue-1"]);
    // Deleted by hand, so git still lists it.
    std::fs::remove_dir_all(fixture.tree("issue-3")).expect("delete the worktree");
    fixture.enqueue("[\"w5-1\"]\n[\"w5-3\"]\n[\"w5-2\"]\n");
    let out = fixture.tick();
    assert_eq!(
        (out.code, fixture.started(), fixture.queue()),
        (1, vec!["w5-2".to_owned()], String::new()),
        "{}",
        out.text()
    );
    for name in ["w5-1", "w5-3"] {
        let dropped = format!("{name}: dropped, its issue has no worktree");
        assert!(out.stderr.contains(&dropped), "{}", out.stderr);
    }
    assert!(!Path::new(&fixture.tree("issue-1")).exists());
}

#[test]
fn a_tick_keeps_a_refused_launch_and_starts_the_next() {
    let fixture = Fixture::new("tick-refused");
    fixture.worktree("issue-1");
    fixture.worktree("issue-2");
    let copy = PathBuf::from(fixture.tree("issue-1")).join(".claude/bin/claude-hooks");
    std::fs::remove_file(&copy).expect("remove the copy");
    symlink(fixture.root.join("outside"), &copy).expect("plant the link");
    fixture.enqueue("[\"w5-1\"]\n[\"w5-2\"]\n");
    let out = fixture.tick();
    assert_eq!(
        (out.code, fixture.started(), fixture.queue()),
        (1, vec!["w5-2".to_owned()], "[\"w5-1\"]\n".to_owned()),
        "{}",
        out.text()
    );
    assert!(out.stderr.contains("w5-1: stays queued"), "{}", out.stderr);
}

#[test]
fn a_tick_refuses_a_queue_with_a_line_that_names_no_worker() {
    let fixture = Fixture::new("tick-unreadable");
    fixture.worktree("issue-1");
    for line in ["w5-1", "[]", "[\"--queue\"]"] {
        let queue = format!("[\"w5-1\"]\n{line}\n");
        fixture.enqueue(&queue);
        let out = fixture.tick();
        assert_eq!(
            (out.code, fixture.started(), fixture.queue()),
            (2, vec![], queue),
            "{line}: {}",
            out.text()
        );
        assert!(out.stderr.contains("line 2"), "{line}: {}", out.stderr);
    }
}

#[test]
fn a_tick_with_no_tmux_session_keeps_the_queue() {
    let fixture = Fixture::new("tick-no-session");
    fixture.worktree("issue-1");
    fixture.enqueue("[\"w5-1\"]\n");
    let mut command = fixture.verb("launch-tick", &[]);
    let out = run(command.env("TMUX_NO_SESSION", "1"), "");
    assert_eq!(
        (out.code, fixture.queue()),
        (2, "[\"w5-1\"]\n".to_owned()),
        "{}",
        out.text()
    );
    assert!(out.stderr.contains("no tmux session"), "{}", out.stderr);
}

#[test]
fn a_real_tmux_counts_the_launched_worker_against_the_cap() {
    let fixture = Fixture::new("real-cap");
    fixture.project_env("WORKER_CAP=1\n");
    fixture.worktree("issue-1");
    fixture.worktree("issue-2");
    let records = fixture.root.display().to_string();
    executable(
        &fixture.root.join("stay/claude"),
        &format!("{}exec sleep 60\n", CLAUDE.replace("$FAKE", &records)),
    );
    let path = path_with(&[&fixture.root.join("stay")]);
    std::fs::create_dir_all(&fixture.work).expect("create the state directory");
    let Some(server) = TmuxServer::start(&fixture.work.join("tmux.sock"), &path) else {
        return;
    };
    // The server's own first window holds no worker, so the one slot is free.
    for name in ["w5-1", "w5-2"] {
        let out = run(fixture.command(&["--queue", name]).env("PATH", &path), "");
        assert_eq!(out.code, 0, "{}", out.text());
    }
    let windows = server.tmux(&["list-windows", "-t", "=workers", "-F", "#W"]);
    let workers: Vec<&str> = windows
        .lines()
        .filter(|name| name.starts_with("w5-"))
        .collect();
    assert_eq!(
        (workers, fixture.queue()),
        (vec!["w5-1"], "[\"w5-2\"]\n".to_owned())
    );
}

#[test]
fn a_launch_looks_for_a_window_only_once_it_holds_the_queue_lock() {
    for args in [&["w5-1"][..], &["--queue", "w5-1"]] {
        let fixture = Fixture::new("lock-window");
        fixture.worktree("issue-1");
        std::fs::create_dir_all(&fixture.work).expect("create the state directory");
        let held = fixture.hold_queue_lock();
        let mut command = fixture.command(args);
        let launch = std::thread::spawn(move || run(&mut command, ""));
        // Long enough for a launch that does not wait to get past the window check.
        std::thread::sleep(Duration::from_secs(1));
        // The holder opens the worker's window before it lets go.
        write(&fixture.root.join("windows"), "w5-1\n");
        drop(held);
        let out = launch.join().expect("the launch thread");
        refused(&fixture, &out);
        assert!(
            out.stderr.contains("a w5-1 window is already open"),
            "{args:?}: {}",
            out.stderr
        );
    }
}

#[test]
fn a_launch_holds_the_queue_lock_while_claude_starts() {
    let fixture = Fixture::new("lock-held");
    fixture.worktree("issue-1");
    let mut command = fixture.command(&["w5-1"]);
    let launch = std::thread::spawn(move || run(&mut command, ""));
    while !fixture.root.join("started").exists() && !launch.is_finished() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let lock = File::open(fixture.work.join("launch/queue.lock")).expect("open the lock");
    let taken = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    assert_eq!(taken, -1, "the launch let go of the lock");
    assert_eq!(launch.join().expect("the launch thread").code, 0);
}

#[test]
fn a_plain_launch_removes_its_own_queued_line() {
    let fixture = Fixture::new("direct-dequeues");
    fixture.enqueue("[\"w5-2\"]\n[\"w5-1\",\"--model\",\"opus\"]\n");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(
        (out.code, fixture.queue()),
        (0, "[\"w5-2\"]\n".to_owned()),
        "{}",
        out.text()
    );
}

#[test]
fn a_launch_whose_claude_exits_keeps_its_queued_line() {
    let fixture = Fixture::new("direct-exits");
    fixture.enqueue("[\"w5-1\"]\n");
    let mut command = fixture.command(&["w5-1"]);
    let out = run(command.env("PANE_DEAD", "1"), "");
    assert_eq!(
        (out.code, fixture.queue()),
        (1, "[\"w5-1\"]\n".to_owned()),
        "{}",
        out.text()
    );
}

#[test]
fn a_real_tmux_fails_the_launch_of_a_claude_that_exits_before_the_check_that_stops_keeping_its_pane(
) {
    let fixture = Fixture::new("real-checked");
    fixture.worktree("issue-1");
    fixture.enqueue("[\"w5-1\"]\n");
    let exit = fixture.root.join("exit");
    let claude = format!(
        r#"#!/bin/sh
echo 'error: claude gave up'
while [ ! -e '{}' ]; do sleep 0.1; done
exit 1
"#,
        exit.display()
    );
    executable(&fixture.root.join("stay/claude"), &claude);
    let path = path_with(&[&fixture.root.join("stay")]);
    std::fs::create_dir_all(&fixture.work).expect("create the state directory");
    let Some(server) = TmuxServer::start(&fixture.work.join("tmux.sock"), &path) else {
        return;
    };
    // The launcher's own tmux has claude exit as it is about to turn remain-on-exit off, and
    // runs that call once the pane is dead: the order of the two does not depend on the load.
    // Only a pane seen dead leaves this file: a wait that times out fails the launch too.
    let dead = fixture.root.join("dead");
    let wrapper = format!(
        r##"#!/bin/sh
case "$*" in *-wu*)
  : > '{exit}'
  n=0
  until [ "$('{tmux}' -S '{socket}' display-message -p -t =workers:=w5-1 '#{{pane_dead}}')" = 1 ]; do
    [ $n -lt 1200 ] || exit 1; sleep 0.1; n=$((n + 1))
  done
  : > '{dead}' ;;
esac
exec '{tmux}' "$@"
"##,
        tmux = common::find_on_path("tmux").display(),
        socket = fixture.socket(),
        exit = exit.display(),
        dead = dead.display(),
    );
    executable(&fixture.root.join("wrap/tmux"), &wrapper);
    let launcher = path_with(&[&fixture.root.join("wrap"), &fixture.root.join("stay")]);
    let out = run(fixture.command(&["w5-1"]).env("PATH", launcher), "");
    assert_eq!(
        (
            dead.exists(),
            out.code,
            out.stderr.contains("error: claude gave up"),
            out.stdout.contains("started"),
            fixture.queue(),
            server.tmux(&["list-windows", "-t", "=workers", "-F", "#W"])
        ),
        (
            true,
            1,
            true,
            false,
            "[\"w5-1\"]\n".to_owned(),
            server.tmux(&["display-message", "-p", "#W"])
        ),
        "{}",
        out.text()
    );
}

#[test]
fn a_plain_launch_with_an_unreadable_queue_warns_and_starts() {
    let fixture = Fixture::new("direct-unreadable");
    fixture.enqueue("junk\n");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(
        (out.code, fixture.started(), fixture.queue()),
        (0, vec!["w5-1".to_owned()], "junk\n".to_owned()),
        "{}",
        out.text()
    );
    assert!(out.stderr.contains("line 1"), "{}", out.stderr);
}

#[test]
fn a_plain_launch_that_cannot_lock_the_queue_warns_and_starts() {
    let fixture = Fixture::new("direct-unlockable");
    std::fs::create_dir_all(fixture.work.join("launch/queue.lock")).expect("block the lock");
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(
        (out.code, fixture.started()),
        (0, vec!["w5-1".to_owned()]),
        "{}",
        out.text()
    );
    assert!(out.stderr.contains("launch/queue.lock"), "{}", out.stderr);
}

#[test]
fn a_queued_launch_and_a_tick_refuse_a_queue_lock_they_cannot_open() {
    let fixture = Fixture::new("unlockable");
    fixture.worktree("issue-1");
    std::fs::create_dir_all(fixture.work.join("launch/queue.lock")).expect("block the lock");
    for out in [fixture.launch(&["--queue", "w5-1"]), fixture.tick()] {
        assert_eq!((out.code, fixture.started()), (2, vec![]), "{}", out.text());
        assert!(out.stderr.contains("cannot lock"), "{}", out.stderr);
    }
}

#[test]
fn a_queue_lock_still_held_after_the_wait_refuses_every_launch_and_the_tick() {
    let runs: [(&str, &str, &[&str]); 3] = [
        ("stuck-plain", "worker-launch", &["w5-1"]),
        ("stuck-queue", "worker-launch", &["--queue", "w5-1"]),
        ("stuck-tick", "launch-tick", &[]),
    ];
    let (done, finished) = std::sync::mpsc::channel();
    let held: Vec<(Fixture, File)> = runs
        .iter()
        .enumerate()
        .map(|(row, (test, verb, args))| {
            let fixture = Fixture::new(test);
            fixture.worktree("issue-1");
            let lock = fixture.hold_queue_lock();
            fixture.enqueue("[\"w5-1\"]\n");
            let mut command = fixture.verb(verb, args);
            let done = done.clone();
            let begun = Instant::now();
            std::thread::spawn(move || {
                let out = run(&mut command, "");
                done.send((row, begun.elapsed(), out))
            });
            (fixture, lock)
        })
        .collect();
    for _ in &runs {
        // A run that waits for as long as the lock is held fails here, not by hanging.
        let (row, took, out) = finished
            .recv_timeout(Duration::from_secs(90))
            .expect("every run gives up on the lock");
        let (fixture, _) = &held[row];
        assert!(took >= Duration::from_secs(30), "{:?}: {took:?}", runs[row]);
        assert_eq!(
            (out.code, fixture.started(), fixture.tmux_log()),
            (2, vec![], vec![]),
            "{:?}: {}",
            runs[row],
            out.text()
        );
        assert_eq!(fixture.queue(), "[\"w5-1\"]\n", "{:?}", runs[row]);
        let named = format!(
            "{} is still locked after 30 s",
            fixture.work.join("launch/queue.lock").display()
        );
        assert!(out.stderr.contains(&named), "{}", out.stderr);
    }
}

#[test]
fn a_queue_write_that_fails_leaves_the_queue_as_it_was() {
    let fixture = Fixture::new("write-fails");
    fixture.worktree("issue-1");
    write(&fixture.root.join("windows"), "w5-1\n");
    let queue = "[\"w5-1\"]\n[\"w5-2\"]\n";
    fixture.enqueue(queue);
    std::fs::create_dir_all(fixture.work.join("launch/queue.txt.new")).expect("block the write");
    let out = fixture.tick();
    assert_eq!(
        (out.code, fixture.queue()),
        (2, queue.to_owned()),
        "{}",
        out.text()
    );
    assert!(
        out.stderr.contains("launch/queue.txt.new"),
        "{}",
        out.stderr
    );
}

#[test]
#[allow(unsafe_code)]
fn a_queue_write_cut_short_keeps_the_queue_and_removes_the_new_file() {
    use std::os::unix::process::CommandExt;
    let fixture = Fixture::new("write-short");
    fixture.worktree("issue-1");
    write(&fixture.root.join("windows"), "w5-1\n");
    let queue = format!("[\"w5-1\"]\n[\"w5-2\",\"{}\"]\n", "x".repeat(4096));
    fixture.enqueue(&queue);
    let mut command = fixture.verb("launch-tick", &[]);
    // SAFETY: signal and setrlimit are async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            // Ignored, so a write past the limit fails instead of killing the process.
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let limit = libc::rlimit {
                rlim_cur: 1024,
                rlim_max: 1024,
            };
            match libc::setrlimit(libc::RLIMIT_FSIZE, &limit) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        })
    };
    let out = run(&mut command, "");
    assert_eq!((out.code, fixture.queue()), (2, queue), "{}", out.text());
    assert!(!fixture.work.join("launch/queue.txt.new").exists());
}

#[test]
fn a_new_queue_file_left_by_a_crash_is_overwritten() {
    let fixture = Fixture::new("write-stale-new");
    write(&fixture.root.join("windows"), "w5-1\n");
    fixture.enqueue("[\"w5-1\"]\n");
    let next = fixture.work.join("launch/queue.txt.new");
    write(&next, "[\"w5-2\"]\n");
    let out = fixture.tick();
    assert_eq!(
        (out.code, fixture.queue()),
        (1, String::new()),
        "{}",
        out.text()
    );
    assert!(!next.exists());
}

#[test]
fn a_queue_that_cannot_be_read_is_refused_and_kept() {
    let fixture = Fixture::new("queue-not-text");
    fixture.capped(1, 1);
    fixture.worktree("issue-1");
    std::fs::create_dir_all(fixture.work.join("launch")).expect("create the launch directory");
    let path = fixture.work.join("launch/queue.txt");
    let queue: &[u8] = b"[\"w5-2\"]\n\xff\n";
    std::fs::write(&path, queue).expect("write the queue");
    for out in [fixture.launch(&["--queue", "w5-1"]), fixture.tick()] {
        assert_eq!(out.code, 2, "{}", out.text());
        assert_eq!(std::fs::read(&path).expect("read the queue"), queue);
    }
}

#[test]
fn a_tick_drops_a_launch_whose_window_is_open_even_at_the_cap() {
    let fixture = Fixture::new("tick-open");
    fixture.capped(1, 1);
    fixture.worktree("issue-1");
    fixture.worktree("issue-2");
    write(&fixture.root.join("windows"), "w5-1\n");
    fixture.enqueue("[\"w5-1\"]\n[\"w5-2\"]\n");
    let out = fixture.tick();
    assert_eq!(
        (out.code, fixture.started(), fixture.queue()),
        (1, vec![], "[\"w5-2\"]\n".to_owned()),
        "{}",
        out.text()
    );
    let dropped = "w5-1: dropped, it already runs";
    assert!(out.stderr.contains(dropped), "{}", out.stderr);
}

#[test]
fn a_tick_drops_a_launch_whose_issue_number_only_prefixes_another_worktree() {
    let fixture = Fixture::new("tick-prefix");
    fixture.worktree("issue-10");
    fixture.enqueue("[\"w5-1\"]\n");
    let out = fixture.tick();
    assert_eq!(
        (out.code, fixture.started(), fixture.queue()),
        (1, vec![], String::new()),
        "{}",
        out.text()
    );
    assert!(!Path::new(&fixture.tree("issue-1")).exists());
}

#[test]
fn worktree_config_false_launches() {
    let fixture = Fixture::new("worktree-config-false");
    git(
        &fixture.repo,
        &["config", "extensions.worktreeConfig", "false"],
    );
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

// Claude Code's matching of a Bash rule: `*` matches any text, and a trailing ` *` that is the
// rule's only wildcard also matches the bare command; `:*` at the end is that trailing wildcard.
fn rule_matches(rule: &str, command: &str) -> bool {
    let Some(pattern) = rule
        .strip_prefix("Bash(")
        .and_then(|rule| rule.strip_suffix(')'))
    else {
        return false;
    };
    let pattern = pattern
        .strip_suffix(":*")
        .map_or(pattern.to_owned(), |head| format!("{head} *"));
    let parts: Vec<&str> = pattern.split('*').collect();
    let matched = if parts.len() == 1 {
        pattern == command
    } else {
        let (first, last) = (parts[0], parts[parts.len() - 1]);
        let mut rest = command.strip_prefix(first);
        for part in &parts[1..parts.len() - 1] {
            rest = rest.and_then(|rest| rest.find(part).map(|at| &rest[at + part.len()..]));
        }
        rest.is_some_and(|rest| rest.ends_with(last))
    };
    matched
        || parts.len() == 2
            && pattern
                .strip_suffix(" *")
                .is_some_and(|bare| bare == command)
}

// What the hook refuses as a secrets tool, and a sandboxed call would otherwise run unasked:
// each must be denied by a rule of the launch settings, and no ordinary call may be.
#[test]
fn each_secrets_tool_the_hook_refuses_is_denied_by_a_launch_rule() {
    let fixture = Fixture::new("secrets-deny");
    fixture.worktree("issue-1");
    let settings = fixture.settings(&["w5-1"]);
    let deny = strings(&settings["permissions"]["deny"]);
    let refused = [
        "op read op://v/i",
        "op",
        "vault kv get secret/app",
        "security find-generic-password -s x -w",
        "security",
        "/usr/bin/security dump-keychain",
        "/usr/local/bin/op run -- x",
        "/opt/homebrew/bin/vault read x",
        "aws ssm get-parameter --name x",
        "aws --profile p ssm put-parameter --name x",
        "aws --region eu-west-1 secretsmanager get-secret-value",
        "aws --profile p ssm",
        "aws secretsmanager list-secrets",
        "/usr/local/bin/aws ssm get-parameter --name x",
        "/opt/homebrew/bin/gcloud secrets list",
        "gcloud --project p secrets",
        "gcloud secrets list",
        "gcloud --project p secrets versions access latest --secret x",
        "pnpm secrets:dev:set",
        "pnpm run secrets.dev",
        "npm run secrets_push",
        "npm run-script secrets-dev",
        "npm rum secrets:get",
        "npm urn secrets",
        "yarn secrets",
        "pnpm run secrets",
    ];
    for command in refused {
        assert!(
            deny.iter().any(|rule| rule_matches(rule, command)),
            "no deny rule matches {command:?}"
        );
    }
    Lead::new("secrets-deny-hook").assert_no_grant_route(
        Path::new("."),
        &refused,
        "a secrets tool",
    );
    for command in [
        "ls docs/security",
        "opencode run x",
        "vaulted ls",
        "securityfoo x",
        "aws s3 ls",
        "gcloud compute list",
        "pnpm run build",
        "git push origin feature/issue-204",
    ] {
        let hit = deny.iter().find(|rule| rule_matches(rule, command));
        assert!(hit.is_none(), "{hit:?} denies {command:?}");
    }
}

/// What the launcher wrote into the state directory's `launch/`, read back.
fn written(fixture: &Fixture, file: &str) -> String {
    fixture.record(&fixture.work.join("launch").join(file))
}

#[test]
fn a_checkout_without_worker_templates_launches_from_the_built_in_ones() {
    let fixture = Fixture::new("builtin");
    std::fs::remove_dir_all(fixture.repo.join(".claude/worker")).expect("remove the templates");
    let settings = fixture.settings(&["w5-1"]);
    assert!(settings.get("sandbox").is_some(), "{settings}");
    let prompt = written(&fixture, "w5-1.prompt.md");
    assert!(prompt.contains("w5-1"), "{prompt}");
    let bindings = written(&fixture, "workers.tmux.conf");
    assert!(
        !bindings.is_empty()
            && !bindings.contains("@AGENT_WORK@")
            && !bindings.contains("@CLAUDE_HOOKS@"),
        "{bindings}"
    );
    assert!(fixture
        .tmux_log()
        .iter()
        .any(|call| call.contains("source-file")));
}

// The binary embeds the repository's own files, so a launch with none in the checkout writes what
// a launch with them does.
#[test]
fn the_built_in_templates_launch_what_this_repositorys_worker_files_launch() {
    let with = Fixture::new("builtin-same-with");
    let without = Fixture::new("builtin-same-without");
    std::fs::remove_dir_all(without.repo.join(".claude/worker")).expect("remove the templates");
    with.settings(&["w5-1"]);
    without.settings(&["w5-1"]);
    for file in ["w5-1.prompt.md", "w5-1.settings.json", "workers.tmux.conf"] {
        let (a, b) = (written(&with, file), written(&without, file));
        // The two fixtures differ only in their paths, so compare with those taken out.
        let plain = |text: String, fixture: &Fixture| {
            text.replace(&fixture.root.display().to_string(), "ROOT")
        };
        assert_eq!(plain(a, &with), plain(b, &without), "{file}");
    }
}

#[test]
fn a_checkouts_own_worker_template_wins_over_the_built_in_one() {
    let fixture = Fixture::new("own-template");
    write(
        &fixture.repo.join(".claude/worker/worker-prompt.md"),
        "OWN PROMPT\n",
    );
    write(
        &fixture.repo.join(".claude/worker/workers.tmux.conf"),
        "# OWN BINDINGS @AGENT_WORK@\n",
    );
    fixture.settings(&["w5-1"]);
    assert!(written(&fixture, "w5-1.prompt.md").contains("OWN PROMPT"));
    let bindings = written(&fixture, "workers.tmux.conf");
    assert!(
        bindings.contains("# OWN BINDINGS")
            && bindings.contains(&fixture.work.display().to_string()),
        "{bindings}"
    );
}

#[test]
fn a_prompt_holding_each_placeholder_the_binary_fills_still_launches() {
    let fixture = Fixture::new("known-placeholders");
    write(
        &fixture.repo.join(".claude/worker/worker-prompt.md"),
        "@AGENT_WORK@ @WORKER@ @LEAD@ @TICKET@ @TICKET_NAME@ @TICKET_COMMENT@ @ISSUE@ @WORKTREE@ @REPO@\n",
    );
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let prompt = written(&fixture, "w5-1.prompt.md");
    assert!(!prompt.contains('@'), "{prompt}");
}

#[test]
fn a_prompt_placeholder_the_binary_cannot_fill_refuses_before_any_worktree() {
    let fixture = Fixture::new("unknown-placeholder");
    write(
        &fixture.repo.join(".claude/worker/worker-prompt.md"),
        "@WORKER@ reads @NEW_THING@, not someone@example.com or `@types/node`.\n",
    );
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(
        out.text().contains("holds @NEW_THING@, which") && out.text().contains("`bash setup.sh`"),
        "{}",
        out.text()
    );
    assert!(!fixture.repo.join(".worktrees/issue-1").exists());
    assert_eq!(fixture.started_in(), "", "claude started");
}

#[test]
fn a_template_that_exists_but_cannot_be_read_refuses_instead_of_falling_back() {
    let fixture = Fixture::new("unreadable-template");
    let path = fixture.repo.join(".claude/worker/worker-prompt.md");
    std::fs::remove_file(&path).expect("remove the prompt");
    std::fs::create_dir(&path).expect("a directory in its place");
    let out = fixture.launch(&["w5-1"]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.started_in(), "", "claude started");
}

#[test]
fn a_dangling_link_in_place_of_a_template_refuses_instead_of_falling_back() {
    let fixture = Fixture::new("dangling-template");
    let path = fixture.repo.join(".claude/worker/worker-prompt.md");
    std::fs::remove_file(&path).expect("remove the prompt");
    symlink("gone.md", &path).expect("plant the link");
    let out = fixture.launch(&["w5-1"]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.started_in(), "", "claude started");
}

const FAKE_TOKEN: &str = "fake-worker-token-0123";

/// Claude that records the GitHub variables it was started with, then runs as `CLAUDE` does.
fn recording_github(fixture: &Fixture) {
    let record =
        "#!/bin/sh\nprintf '%s\\n' \"$GH_TOKEN\" \"$GH_CONFIG_DIR\" > \"$FAKE/github.env\"";
    let claude = CLAUDE.replacen("#!/bin/sh", record, 1);
    executable(&fixture.root.join("bin/claude"), &claude);
}

/// Every regular file under `dir`, with its text.
fn texts(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("list a directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            found.extend(texts(&path));
        } else if path.is_file() {
            let bytes = std::fs::read(&path).expect("read a file");
            found.push((path, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
    found
}

#[test]
fn a_worker_gets_the_token_of_the_named_file_and_nothing_written_holds_it() {
    for (test, home) in [("token-abs", false), ("token-home", true)] {
        let fixture = Fixture::new(test);
        fixture.worktree("issue-1");
        recording_github(&fixture);
        let file = fixture.root.join("home/token");
        // The window strips what the launch's check does.
        write(&file, &format!(" {FAKE_TOKEN}\r\n"));
        let value = if home {
            "~/token".to_owned()
        } else {
            file.display().to_string()
        };
        fixture.project_env(&format!("WORKER_GH_TOKEN_FILE=\"{value}\"\n"));
        let out = fixture.launch(&["w5-1"]);
        assert_eq!(out.code, 0, "{}", out.text());
        let config = fixture.work.join("gh-config");
        assert_eq!(
            fixture.record(&fixture.root.join("github.env")),
            format!("{FAKE_TOKEN}\n{}\n", config.display())
        );
        assert_eq!(
            texts(&config),
            [(config.join("config.yml"), "version: \"1\"\n".to_owned())]
        );
        assert!(!out.text().contains(FAKE_TOKEN), "{}", out.text());
        let logs = ["tmux.log", "claude.args"].map(|name| fixture.root.join(name));
        let logs = logs.map(|path| (path.clone(), fixture.record(&path)));
        for (path, text) in texts(&fixture.work).into_iter().chain(logs) {
            assert!(!text.contains(FAKE_TOKEN), "{}", path.display());
        }
    }
}

#[test]
fn the_token_file_and_the_gh_config_are_write_denied() {
    let fixture = Fixture::new("token-denies");
    fixture.worktree("issue-1");
    let file = fixture.root.join("real-token");
    write(&file, FAKE_TOKEN);
    let link = fixture.root.join("linked-token");
    symlink(&file, &link).expect("link to the token");
    fixture.project_env(&format!("WORKER_GH_TOKEN_FILE=\"{}\"\n", link.display()));
    let settings = fixture.settings(&["w5-1"]);
    let denied = strings(&settings["sandbox"]["filesystem"]["denyWrite"]);
    let rules = strings(&settings["permissions"]["deny"]);
    for path in [&file, &link, &fixture.work.join("gh-config")] {
        let path = path.display().to_string();
        assert!(denied.contains(&path), "{path}");
        assert!(rules.contains(&format!("Edit(/{path})")), "{path}");
    }
}

#[test]
fn with_no_github_app_the_settings_window_and_prompt_are_unchanged() {
    let fixture = Fixture::new("app-off");
    fixture.worktree("issue-1");
    recording_github(&fixture);
    let launched = |project: &str| {
        fixture.project_env(project);
        let mut command = fixture.command(&["w5-1"]);
        command
            .env("GH_TOKEN", "ghp_inherited")
            .env_remove("GH_CONFIG_DIR");
        let out = run(&mut command, "");
        assert_eq!(out.code, 0, "{}", out.text());
        let launch = |name: &str| fixture.record(&fixture.work.join("launch").join(name));
        let window = fixture
            .tmux_log()
            .into_iter()
            .rfind(|line| line.contains("new-window"));
        (
            launch("w5-1.settings.json"),
            window.expect("a window"),
            launch("w5-1.prompt.md"),
            fixture.record(&fixture.root.join("github.env")),
        )
    };
    let unset = launched("");
    assert_eq!(launched("GITHUB_APP_ID=\"\"\n"), unset);
    let (settings, window, prompt, github) = unset;
    let settings: Value = serde_json::from_str(&settings).expect("settings JSON");
    assert_eq!(settings["sandbox"]["credentials"], Value::Null);
    // With no App too: another project of the machine may hold a key there.
    let others = "~/.agent-work/*/private";
    let denied = strings(&settings["sandbox"]["filesystem"]["denyRead"]);
    assert!(denied.contains(&others.to_owned()), "{denied:?}");
    let rules = strings(&settings["permissions"]["deny"]);
    assert!(rules.contains(&format!("Read({others}/**)")), "{rules:?}");
    for word in ["GH_CONFIG_DIR", "GH_TOKEN", "unset"] {
        assert!(!window.contains(word), "{window}");
    }
    for verb in ["app-token", "post", "thread"] {
        let rule = format!("Bash(claude-hooks {verb} *)");
        assert!(!strings(&settings["permissions"]["deny"]).contains(&rule));
    }
    let ready = "ask the lead to mark it ready";
    assert!(!prompt.contains(ready), "{prompt}");
    assert_eq!(github, "ghp_inherited\n\n");
    assert!(!fixture.work.join("gh-config").exists());
}

const BOT_TOKEN: &str = "ghs_fake-bot-token";
const APP: &str = "GITHUB_APP_ID=\"123456\"\n";

/// A fixture whose project sets an App, with a key made for the test.
fn app_fixture(test: &str) -> Fixture {
    let fixture = Fixture::new(test);
    fixture.worktree("issue-1");
    fixture.project_env(APP);
    let key = fixture.work.join("private/github-app.pem");
    std::fs::create_dir_all(key.parent().expect("a directory")).expect("create private");
    let made = Command::new("openssl")
        .args(["genrsa", "-out"])
        .arg(&key)
        .arg("2048")
        .output()
        .expect("run openssl");
    assert!(made.status.success(), "{made:?}");
    fixture
}

#[test]
fn a_worker_of_an_app_gets_the_bots_token_and_none_of_the_users() {
    let fixture = app_fixture("app-on");
    let record = "#!/bin/sh\nprintf '%s\\n' \"$GH_TOKEN\" \"$GITHUB_TOKEN\" \"$MY_PAT$MY_CLASSIC\" \"$MY_OAUTH$MY_APP$MY_USER$MY_REFRESH\" \"$GH_CONFIG_DIR\" > \"$FAKE/github.env\"";
    executable(
        &fixture.root.join("bin/claude"),
        &CLAUDE.replacen("#!/bin/sh", record, 1),
    );
    // Another project's key, listed by its path for the readers that take no glob.
    let elsewhere = fixture.root.join("home/.agent-work/elsewhere/private");
    std::fs::create_dir_all(&elsewhere).expect("create another private folder");
    let bare = fixture.root.join("home/.agent-work/bare");
    std::fs::create_dir_all(&bare).expect("create a project with no key");
    let mut command = fixture.command(&["w5-1"]);
    command
        .env("GH_TOKEN", "inherited")
        .env("GITHUB_TOKEN", "inherited")
        .env("MY_PAT", "github_pat_inherited")
        .env("MY_CLASSIC", "ghp_x")
        .env("MY_OAUTH", "gho_x")
        .env("MY_APP", "ghs_x")
        .env("MY_USER", "ghu_x")
        .env("MY_REFRESH", "ghr_x");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        out.text().contains("claude-hooks workers"),
        "{}",
        out.text()
    );
    assert!(
        out.text().contains("claude-hooks app-token"),
        "{}",
        out.text()
    );

    let config = fixture.work.join("gh-config");
    assert_eq!(
        fixture.record(&fixture.root.join("github.env")),
        format!("\n\n\n\n{}\n", config.display())
    );
    assert_eq!(
        fixture.record(&config.join("config.yml")),
        "version: \"1\"\n"
    );
    let hosts = config.join("hosts.yml");
    assert_eq!(
        fixture.record(&hosts),
        format!(
            "# app 123456, repository acme/tool\n# checkout {}\ngithub.com:\n    oauth_token: {BOT_TOKEN}\n",
            fixture.repo.display()
        )
    );
    let mode = std::fs::metadata(&hosts).expect("the token file").mode();
    assert_eq!(mode & 0o777, 0o600);
    let requests = fixture.record(&fixture.root.join("curl.stdin"));
    for part in [
        "/repos/acme/tool/installation\"",
        "/app/installations/42/access_tokens\"",
        r#"data = "{\"repositories\":[\"tool\"]}""#,
    ] {
        assert!(requests.contains(part), "{part}: {requests}");
    }
    // The request is signed as the App, for ten minutes, by its key.
    let bearer = requests
        .split_once("Bearer ")
        .and_then(|(_, rest)| rest.split_once('"'))
        .expect("a bearer")
        .0;
    let (signed, signature) = bearer.rsplit_once('.').expect("a signature");
    let decoded = |part: &str| {
        assert!(!part.contains(['=', '+', '/']), "not base64url: {part}");
        let mut text = part.replace('-', "+").replace('_', "/");
        text.push_str(&"=".repeat((4 - text.len() % 4) % 4));
        let file = fixture.root.join("jwt.b64");
        write(&file, &format!("{text}\n"));
        let out = Command::new("openssl")
            .args(["base64", "-d", "-A", "-in"])
            .arg(&file)
            .output()
            .expect("run openssl");
        assert!(out.status.success(), "{out:?}");
        out.stdout
    };
    let claims = signed.split_once('.').expect("claims").1;
    let claims: Value = serde_json::from_slice(&decoded(claims)).expect("claims JSON");
    assert_eq!(claims["iss"], "123456");
    assert_eq!(
        claims["exp"].as_u64().expect("exp") - claims["iat"].as_u64().expect("iat"),
        600
    );
    let (public, message, mark) = (
        fixture.root.join("public.pem"),
        fixture.root.join("jwt.signed"),
        fixture.root.join("jwt.signature"),
    );
    write(&message, signed);
    std::fs::write(&mark, decoded(signature)).expect("write the signature");
    let openssl = |command: &mut Command| {
        let out = command.output().expect("run openssl");
        assert!(out.status.success(), "{out:?}");
    };
    openssl(
        Command::new("openssl")
            .args(["rsa", "-pubout", "-in"])
            .arg(fixture.work.join("private/github-app.pem"))
            .arg("-out")
            .arg(&public),
    );
    openssl(
        Command::new("openssl")
            .args(["dgst", "-sha256", "-verify"])
            .arg(&public)
            .arg("-signature")
            .arg(&mark)
            .arg(&message),
    );

    let launch = |name: &str| fixture.record(&fixture.work.join("launch").join(name));
    let settings: Value =
        serde_json::from_str(&launch("w5-1.settings.json")).expect("settings JSON");
    let unset = settings["sandbox"]["credentials"]["envVars"].to_string();
    for name in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "MY_PAT",
        "MY_CLASSIC",
        "MY_OAUTH",
        "MY_APP",
        "MY_USER",
        "MY_REFRESH",
    ] {
        assert!(
            unset.contains(&format!("\"name\":\"{name}\"")),
            "{name}: {unset}"
        );
    }
    let denied = strings(&settings["sandbox"]["filesystem"]["denyRead"]);
    for path in ["~/.agent-work/*/private", &elsewhere.display().to_string()] {
        assert!(denied.contains(&path.to_owned()), "{path}: {denied:?}");
    }
    let absent = bare.join("private").display().to_string();
    assert!(!denied.contains(&absent), "{denied:?}");
    let denied = strings(&settings["sandbox"]["filesystem"]["denyWrite"]);
    assert!(denied.contains(&config.display().to_string()));
    let rules = strings(&settings["permissions"]["deny"]);
    for verb in ["app-token", "post", "thread"] {
        let rule = format!("Bash(claude-hooks {verb} *)");
        assert!(rules.contains(&rule), "{rule}");
    }
    let prompt = launch("w5-1.prompt.md");
    assert!(prompt.contains("ask the lead to mark it ready"), "{prompt}");
    for part in [
        "A 401 from `gh`",
        "ask the lead to run `claude-hooks app-token`",
        "`claude-hooks workers` is running",
    ] {
        assert!(prompt.contains(part), "{part}: {prompt}");
    }

    // Neither the token nor the JSON web token is in an argument, a file the launch writes or
    // what it says: `eyJ` starts every JSON web token.
    let mut seen = vec![("output".into(), out.text())];
    seen.extend(["tmux.log", "claude.args", "curl.args"].map(|name| {
        (
            fixture.root.join(name),
            fixture.record(&fixture.root.join(name)),
        )
    }));
    seen.extend(texts(&fixture.work.join("launch")));
    for (path, text) in seen {
        for secret in [BOT_TOKEN, "eyJ", "ghp_x"] {
            assert!(!text.contains(secret), "{secret}: {}", path.display());
        }
    }

    // A token under half an hour old is kept, and an older one renewed.
    let calls = || {
        fixture
            .record(&fixture.root.join("curl.args"))
            .lines()
            .count()
    };
    assert_eq!(calls(), 2);
    let renew = || run(&mut fixture.verb("app-token", &[]), "");
    assert_eq!(renew().code, 0);
    assert_eq!(calls(), 2);
    age(&hosts, 31);
    let out = run(
        fixture.verb("app-token", &[]).env("AGENT_WORKER", "w5-1"),
        "",
    );
    assert!(out.text().contains("never mints"), "{}", out.text());
    assert_eq!(calls(), 2);
    assert_eq!(renew().code, 0);
    assert_eq!(calls(), 4);
    // `-q` first: no `~/.curlrc` sees the signed request.
    for line in fixture.record(&fixture.root.join("curl.args")).lines() {
        assert!(line.starts_with("-q "), "{line}");
    }
    age(&hosts, 29);
    assert_eq!(renew().code, 0);
    assert_eq!(calls(), 4);
    // Replaced, never written in place: a reader sees a whole file, and nobody else reads it.
    age(&hosts, 31);
    std::fs::set_permissions(&hosts, std::fs::Permissions::from_mode(0o644))
        .expect("open the token file");
    let inode = std::fs::metadata(&hosts).expect("the token file").ino();
    assert_eq!(renew().code, 0);
    let renewed = std::fs::metadata(&hosts).expect("the token file");
    assert_ne!(renewed.ino(), inode);
    assert_eq!(renewed.mode() & 0o777, 0o600);
    age(&hosts, 31);
    run(&mut fixture.verb("watch", &["--once"]), "");
    assert_eq!(calls(), 8, "the watch renews it");
}

#[test]
fn app_token_refuses_a_repository_whose_config_a_worker_writes() {
    let fixture = app_fixture("app-pin");
    git(
        &fixture.repo,
        &["config", "extensions.worktreeConfig", "true"],
    );
    let out = run(&mut fixture.verb("app-token", &[]), "");
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(
        out.text().contains("extensions.worktreeConfig"),
        "{}",
        out.text()
    );
    assert!(!fixture.work.join("gh-config/hosts.yml").exists());
}

#[test]
fn with_no_github_app_the_worktrees_settings_env_is_left_alone() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let fixture = Fixture::new("app-off-own");
    fixture.worktree("issue-1");
    let local = PathBuf::from(fixture.tree("issue-1")).join(".claude/settings.local.json");
    write(&local, r#"{"env":{"GH_TOKEN":"mine"}}"#);
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_launch_with_an_app_refuses_what_would_give_the_worker_the_users_token() {
    let fixture = app_fixture("app-refused");
    let home = |path: &str| fixture.root.join("home").join(path);
    write(&home("token"), FAKE_TOKEN);
    let refused = |project: &str, why: &str| {
        fixture.project_env(&format!("{APP}{project}"));
        let out = fixture.launch(&["w5-1"]);
        assert_ne!(out.code, 0, "{project}: {}", out.text());
        assert!(out.text().contains(why), "{project}: {}", out.text());
        assert_eq!(fixture.started_in(), "", "{project}: claude started");
    };
    refused("WORKER_GH_TOKEN_FILE=\"~/token\"\n", "empty one of the two");
    let private = fixture.work.join("private").display().to_string();
    let reads = |path: &str| format!("WORKER_ALLOWED_READS=\"{path}\"\n");
    for path in [
        "~",
        "~/.netrc",
        "~/.git-credentials",
        "~/.config/git/credentials",
        "~/Library/Keychains/login.keychain-db",
        "~/.config/g*",
        "~/.netr?",
        "~/.netr[c]",
        "~/x/../.netrc",
        private.as_str(),
    ] {
        refused(&reads(path), "no allowRead may reopen");
    }
    write(&home(".config/gh/hosts.yml"), "oauth_token: x\n");
    refused(&reads("~/.config/gh"), "no allowRead may reopen");
    // The stores that a variable moves.
    for (variable, under, store, allow) in [
        ("GH_CONFIG_DIR", "moved", "moved/hosts.yml", "~/moved"),
        ("XDG_CONFIG_HOME", "xdg", "xdg/gh/hosts.yml", "~/xdg/gh"),
        (
            "XDG_CONFIG_HOME",
            "xdg",
            "xdg/git/credentials",
            "~/xdg/git/credentials",
        ),
    ] {
        write(&home(store), "oauth_token: x\n");
        fixture.project_env(&format!("{APP}{}", reads(allow)));
        let mut command = fixture.command(&["w5-1"]);
        command.env(variable, home(under));
        let out = run(&mut command, "");
        assert!(
            out.text().contains("no allowRead may reopen"),
            "{allow}: {}",
            out.text()
        );
    }

    // The worker's template, which a project may rewrite.
    let template = fixture.repo.join(".claude/worker/worker-settings.json");
    for (pointer, key, value, why) in [
        ("", "env", json!({"GH_TOKEN": "anything"}), "sets GH_TOKEN"),
        (
            "/sandbox/filesystem",
            "allowRead",
            json!(["~/.netrc"]),
            "no allowRead may reopen",
        ),
    ] {
        let mut changed: Value = serde_json::from_str(SETTINGS).expect("the template is JSON");
        changed.pointer_mut(pointer).expect("the object")[key] = value;
        write(&template, &changed.to_string());
        refused("", why);
    }
    write(&template, SETTINGS);

    // A relative entry is read from the checkout.
    write(&fixture.repo.join("moved/hosts.yml"), "oauth_token: x\n");
    fixture.project_env(&format!("{APP}{}", reads("moved")));
    let mut command = fixture.command(&["w5-1"]);
    command.env("GH_CONFIG_DIR", fixture.repo.join("moved"));
    let out = run(&mut command, "");
    assert!(
        out.text().contains("no allowRead may reopen"),
        "{}",
        out.text()
    );

    if !sandbox_refuses(Refused::ClaudeSettings) {
        let settings = home(".claude/settings.json");
        write(
            &settings,
            r#"{"sandbox":{"filesystem":{"allowRead":["~/.netrc"]}}}"#,
        );
        refused("", "no allowRead may reopen");
        for (name, value) in [
            ("GH_CONFIG_DIR", "/elsewhere"),
            ("GH_TOKEN", "anything"),
            ("GITHUB_TOKEN", "anything"),
            ("SETTINGS_PAT", "ghp_in-a-settings-file"),
        ] {
            write(&settings, &format!(r#"{{"env":{{"{name}":"{value}"}}}}"#));
            refused("", &format!("sets {name}"));
        }
        std::fs::remove_file(settings).expect("remove the settings");
        // The worktree's own settings too, which the session loads.
        for file in ["settings.json", "settings.local.json"] {
            let file = PathBuf::from(fixture.tree("issue-1"))
                .join(".claude")
                .join(file);
            for (text, why) in [
                (r#"{"env":{"A_PAT":"github_pat_x"}}"#, "sets A_PAT"),
                (
                    r#"{"sandbox":{"filesystem":{"allowRead":["~/.netrc"]}}}"#,
                    "no allowRead may reopen",
                ),
                ("not json", "is not JSON"),
            ] {
                write(&file, text);
                refused("", why);
            }
            std::fs::remove_file(file).expect("remove the settings");
        }
        // Those launches minted a token before they were refused; a fresh one is kept.
        std::fs::remove_file(fixture.work.join("gh-config/hosts.yml")).expect("remove the token");
    }

    write(
        &fixture.root.join("curl.answer"),
        r#"{"message":"Not Found"}"#,
    );
    refused(
        "",
        "GitHub refused /repos/acme/tool/installation: Not Found",
    );
    write(
        &fixture.root.join("curl.answer"),
        r#"{"id":42,"token":"ghs_a\nuser: x"}"#,
    );
    refused("", "not one word");
    std::fs::remove_file(fixture.root.join("curl.answer")).expect("remove the answer");
    refused("GITHUB_APP_ID=\"an-app\"\n", "numeric id");
    write(&fixture.work.join("private/github-app.pem"), "no key\n");
    refused("", "openssl failed");
    std::fs::remove_file(fixture.work.join("private/github-app.pem")).expect("remove the key");
    refused("", "no private key");

    // With a keychain, `hosts.yml` holds no token: the launch goes on.
    let fixture = app_fixture("app-keychain");
    write(
        &fixture.root.join("home/.config/gh/hosts.yml"),
        "github.com:\n    user: someone\n",
    );
    fixture.project_env(&format!(
        "{APP}WORKER_ALLOWED_READS=\"~/.config/gh/hosts.yml\"\n"
    ));
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_failed_mint_stops_a_launch_only_with_no_usable_token() {
    let fixture = app_fixture("app-kept");
    let renew = || run(&mut fixture.verb("app-token", &[]), "");
    assert_eq!(renew().code, 0);
    write(
        &fixture.root.join("curl.answer"),
        r#"{"message":"Not Found"}"#,
    );
    let hosts = fixture.work.join("gh-config/hosts.yml");

    age(&hosts, 56);
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.text().contains("could not be made"), "{}", out.text());

    age(&hosts, 40);
    assert_eq!(renew().code, 2);
    let out = fixture.launch(&["w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    for part in ["could not be made", "Not Found", "earlier mint"] {
        assert!(out.text().contains(part), "{part}: {}", out.text());
    }
}

#[test]
fn a_saved_token_is_used_for_its_app_and_repository_alone() {
    let fixture = app_fixture("app-pair");
    executable(&fixture.root.join("bin/gh"), "#!/bin/sh\n");
    let renew = || run(&mut fixture.verb("app-token", &[]), "");
    let post = || run(&mut fixture.verb("post", &["issue", "list"]), "");
    let origin = |name: &str| {
        let url = format!("git@github.com:acme/{name}.git");
        git(
            &fixture.repo,
            &["remote", "set-url", "--push", "origin", &url],
        );
    };
    assert_eq!(renew().code, 0);
    assert_eq!(renew().code, 0);
    let requests = fixture.record(&fixture.root.join("curl.args"));
    assert_eq!(
        requests.lines().count(),
        2,
        "the second call keeps the token"
    );
    let hosts = fixture.work.join("gh-config/hosts.yml");
    let saved = fixture.record(&hosts);
    let unrecorded = saved.split_once('\n').expect("a record").1;

    // Each leaves a fresh token that is not this pair's: `tool-2` only starts like `tool`.
    for (app, repository, file) in [
        ("654321", "tool", saved.clone()),
        ("123456", "other", saved.clone()),
        (
            "123456",
            "tool",
            saved.replace("acme/tool\n", "acme/tool-2\n"),
        ),
        ("123456", "tool", unrecorded.to_owned()),
    ] {
        fixture.project_env(&format!("GITHUB_APP_ID=\"{app}\"\n"));
        origin(repository);
        write(&hosts, &file);
        write(
            &fixture.root.join("curl.answer"),
            r#"{"message":"Not Found"}"#,
        );
        let out = post();
        assert_eq!(out.code, 2, "{app} {repository}: {}", out.text());
        let out = fixture.launch(&["w5-1"]);
        assert_eq!(out.code, 2, "{app} {repository}: {}", out.text());
        assert!(out.text().contains("could not be made"), "{}", out.text());
        assert_eq!(fixture.record(&hosts), file);

        std::fs::remove_file(fixture.root.join("curl.answer")).expect("remove the answer");
        let out = renew();
        assert_eq!(out.code, 0, "{app} {repository}: {}", out.text());
        let record = format!("# app {app}, repository acme/{repository}\n");
        assert!(fixture.record(&hosts).starts_with(&record), "{record}");
        assert_eq!(post().code, 0, "{app} {repository}");
    }
}

#[test]
fn a_checkout_sharing_a_state_directory_is_refused_the_token_of_another() {
    let first = app_fixture("app-first");
    let second = app_fixture("app-second");
    let origin = "git@host.example:acme/other.git";
    git(
        &second.repo,
        &["remote", "set-url", "--push", "origin", origin],
    );
    let mint = |fixture: &Fixture| {
        let mut command = fixture.verb("app-token", &[]);
        run(command.env("AGENT_WORK", &first.work), "")
    };
    assert_eq!(mint(&first).code, 0);
    let hosts = first.work.join("gh-config/hosts.yml");
    let saved = first.record(&hosts);

    let launch = |fixture: &Fixture| {
        let mut command = fixture.command(&["w5-1"]);
        run(command.env("AGENT_WORK", &first.work), "")
    };
    for out in [mint(&second), launch(&second)] {
        assert_eq!(out.code, 2, "{}", out.text());
        for part in [
            &first.repo.display().to_string(),
            "close its `watch` window, stop its workers",
        ] {
            assert!(out.text().contains(part), "{part}: {}", out.text());
        }
        assert_eq!(first.record(&hosts), saved);
    }

    // A project.env that cannot be read may still set the App.
    let profile = first.repo.join(".claude/project.env");
    std::fs::remove_file(&profile).expect("remove the profile");
    std::fs::create_dir(&profile).expect("make it a directory");
    assert_eq!(mint(&second).code, 2);
    std::fs::remove_dir(&profile).expect("remove the directory");

    // Its owner now sets no App: the other checkout takes the token over.
    first.project_env("GITHUB_APP_ID=\"\"\n");
    let out = mint(&second);
    assert_eq!(out.code, 0, "{}", out.text());
    let owner = format!("# checkout {}\n", second.repo.display());
    assert!(first.record(&hosts).contains(&owner));
}

#[test]
fn two_checkouts_of_one_repository_and_app_share_its_token() {
    let first = app_fixture("app-clone-first");
    let second = app_fixture("app-clone-second");
    // GitHub takes no account of case in a repository's name.
    let origin = "git@host.example:Acme/Tool.git";
    git(
        &second.repo,
        &["remote", "set-url", "--push", "origin", origin],
    );
    let mint = |fixture: &Fixture| {
        let mut command = fixture.verb("app-token", &[]);
        run(command.env("AGENT_WORK", &first.work), "")
    };
    assert_eq!(mint(&first).code, 0);
    age(&first.work.join("gh-config/hosts.yml"), 40);
    let out = mint(&second);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn post_runs_gh_with_the_bots_token_alone() {
    let fixture = app_fixture("app-post");
    executable(
        &fixture.root.join("bin/gh"),
        "#!/bin/sh\nprintf '%s\\n' \"$GH_TOKEN\" \"$*\" \"$GH_HOST\" \"${GIT_COMMON_DIR:+pinned}\" > \"$FAKE/post.env\"\n",
    );
    let post = |args: &[&str]| {
        let mut command = fixture.verb("post", args);
        command
            .env("GH_TOKEN", "ghp_the-users")
            .env("GH_HOST", "elsewhere.invalid");
        run(&mut command, "")
    };
    let refused = |args: &[&str], why: &str| {
        let out = post(args);
        assert_ne!(out.code, 0, "{args:?}");
        assert!(out.text().contains(why), "{args:?}: {}", out.text());
        assert!(!out.text().contains(BOT_TOKEN), "{args:?}");
        assert!(!fixture.root.join("post.env").exists(), "{args:?}");
    };
    let comment = ["issue", "comment", "5", "--body", "b"];
    refused(&comment, "claude-hooks workers");
    assert_eq!(run(&mut fixture.verb("app-token", &[]), "").code, 0);
    for args in [
        &["auth", "token"][..],
        &["-R", "o/r", "alias", "list"],
        &["config", "get", "git_protocol"],
        &["extension", "list"],
        &["ext", "list"],
    ] {
        refused(args, "gh's setup");
    }
    for args in [
        &["pr", "review", "5", "--approve"][..],
        &["pr", "-R", "o/r", "review", "-a", "5"],
        &["pr", "review", "5", "--approve=true"],
        &["pr", "review", "5", "-ab", "x"],
        &["api", "repos/o/r/pulls/5/reviews", "-f", "event=APPROVE"],
        &["pr", "review", "5", "--body", "x", "-a"],
        &[
            "api",
            "repos/o/r/pulls/5/reviews",
            "-F",
            "input[event]=APPROVE",
        ],
        &[
            "api",
            "graphql",
            "-f",
            "query=mutation($e:E){submitPullRequestReview(event:$e)}",
            "-f",
            "e=APPROVE",
        ],
        &[
            "api",
            "graphql",
            "-f",
            "query=mutation{addPullRequestReview(event:APPROVE)}",
        ],
        &[
            "api",
            "graphql",
            "-f",
            "query=mutation($body:E){submitPullRequestReview(event:$body)}",
            "-f",
            "body=APPROVE",
        ],
        &["api", "repos/o/r/pulls/5/reviews", "-f=event=APPROVE"],
        &["pr", "review", "5", "-bx", "-a"],
    ] {
        refused(args, "approves no PR");
    }
    for args in [
        &["pr", "merge", "5", "--squash"][..],
        &["api", "-X", "PUT", "repos/o/r/pulls/5/merge"],
        &["api", "-X", "PUT", "repos/o/r/pulls/5/Merge"],
        &["api", "-iXPUT", "-H", "a: b", "repos/o/r/pulls/5/merge"],
        &["api", "--method=POST", "repos/o/r/merges", "-f", "base=b"],
        &["api", "--silent", "repos/o/r/pulls/5/merge", "-X", "PUT"],
        &["api", "graphql", "-F=query=mutation{mergePullRequest}"],
        &[
            "api",
            "graphql",
            "-f",
            "query=mutation{disablePullRequestAutoMerge}",
        ],
        &[
            "api",
            "graphql",
            "-f",
            "query=mutation{enablePullRequestAutoMerge}",
        ],
        &["api", "graphql", "-f", "query=mutation{mergePullRequest}"],
        &["api", "graphql", "-f", "query=mutation{mergeBranch}"],
        &["api", "graphql", "-f", "query=mutation{enqueuePullRequest}"],
    ] {
        refused(args, "merges nothing");
    }
    age(&fixture.work.join("gh-config/hosts.yml"), 56);
    refused(&comment, "claude-hooks workers");
    // Written ahead of the clock, as after the clock stepped back.
    std::fs::File::options()
        .write(true)
        .open(fixture.work.join("gh-config/hosts.yml"))
        .and_then(|file| file.set_modified(SystemTime::now() + Duration::from_secs(3600)))
        .expect("date the token ahead");
    refused(&comment, "claude-hooks workers");
    age(&fixture.work.join("gh-config/hosts.yml"), 54);
    // A token file reached through a link is not read.
    let (hosts, kept) = (
        fixture.work.join("gh-config/hosts.yml"),
        fixture.root.join("kept-hosts.yml"),
    );
    std::fs::rename(&hosts, &kept).expect("move the token file");
    symlink(&kept, &hosts).expect("link the token file");
    refused(&comment, "claude-hooks workers");
    std::fs::rename(&kept, &hosts).expect("move it back");
    let out = post(&comment);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        fixture.record(&fixture.root.join("post.env")),
        format!("{BOT_TOKEN}\nissue comment 5 --body b\n\npinned\n")
    );
    for args in [
        &["pr", "comment", "5", "--body", "a"][..],
        &["pr", "create", "--draft", "--base", "main"],
        &["pr", "review", "5", "--comment", "--body", "a"],
        // A body is a value, whatever it says.
        &["pr", "review", "5", "--comment", "--body", "- a rename"],
        &["pr", "review", "5", "-c", "-b", "-a"],
        &["pr", "review", "5", "-c", "-b- a rename"],
        &[
            "api",
            "repos/o/r/pulls/5/comments/1/replies",
            "-f",
            "body=Fixed in src/merge_poll.rs, automerge and mergePullRequest",
        ],
        &["api", "repos/o/r/issues/5/comments", "-f", "body=APPROVE"],
        &[
            "api",
            "graphql",
            "-f",
            "query=mutation($b:String!){addComment(body:$b)}",
            "-f",
            "b=the APPROVE event",
        ],
        &["api", "repos/o/r/issues/5/comments", "-f", "body=approve"],
        &["api", "graphql", "-f", "query=mutation{addComment}"],
    ] {
        let out = post(args);
        assert_eq!(out.code, 0, "{args:?}: {}", out.text());
    }

    std::fs::remove_file(fixture.root.join("post.env")).expect("remove the record");
    fixture.project_env("");
    refused(&comment, "GITHUB_APP_ID is unset");
}

#[test]
fn an_empty_token_file_key_leaves_the_launch_as_it_was() {
    let fixture = Fixture::new("token-unset");
    fixture.worktree("issue-1");
    recording_github(&fixture);
    let launched = |project: &str| {
        fixture.project_env(project);
        let mut command = fixture.command(&["w5-1"]);
        command
            .env("GH_TOKEN", "inherited")
            .env_remove("GH_CONFIG_DIR");
        let out = run(&mut command, "");
        assert_eq!(out.code, 0, "{}", out.text());
        let settings = fixture.record(&fixture.work.join("launch/w5-1.settings.json"));
        let window = fixture
            .tmux_log()
            .into_iter()
            .rfind(|line| line.contains("new-window"));
        let github = fixture.record(&fixture.root.join("github.env"));
        (settings, window, github)
    };
    let unset = launched("");
    assert_eq!(launched("WORKER_GH_TOKEN_FILE=\"\"\n"), unset);
    assert_eq!(unset.2, "inherited\n\n");
    assert!(!unset.1.expect("a window").contains("GH_TOKEN"));
    assert!(!fixture.work.join("gh-config").exists());
}

#[test]
fn a_token_source_that_gives_no_token_stops_the_launch() {
    let fixture = Fixture::new("token-refused");
    let at = |name: &str| fixture.root.join(name).display().to_string();
    write(&fixture.root.join("empty"), "");
    write(&fixture.root.join("blank"), " \n\n");
    write(&fixture.root.join("two"), "fake-one fake-two\n");
    write(&fixture.root.join("dir/inside"), "");
    write(&fixture.root.join("big"), &"a".repeat(4097));
    // No whitespace, and still no token: a byte order mark would reach `gh` with it.
    write(&fixture.root.join("bom"), "\u{feff}fake-one");
    let mut cases = vec![
        (at("missing"), "No such file"),
        (at("empty"), "it is empty"),
        (at("blank"), "it is empty"),
        (at("two"), "more than one word"),
        (at("bom"), "more than one word"),
        (at("dir"), "not a regular file"),
        (at("big"), "larger than 4096 bytes"),
        ("relative/token".to_owned(), "absolute or ~/ path"),
        // A token pasted in the key's place must not be printed back.
        (FAKE_TOKEN.to_owned(), "absolute or ~/ path"),
    ];
    // A path that is UTF-8 until its link is resolved. macOS refuses to make such a name.
    if cfg!(target_os = "linux") {
        let target = fixture.root.join(OsStr::from_bytes(b"tok\xff"));
        std::fs::write(&target, FAKE_TOKEN).expect("write the token");
        symlink(&target, fixture.root.join("odd")).expect("link to the token");
        cases.push((at("odd"), "its path is not UTF-8"));
    }
    for (value, reason) in cases {
        fixture.project_env(&format!("WORKER_GH_TOKEN_FILE=\"{value}\"\n"));
        let out = fixture.launch(&["w5-1"]);
        refused(&fixture, &out);
        let text = out.text();
        assert!(text.contains("WORKER_GH_TOKEN_FILE"), "{text}");
        assert!(text.contains(reason), "{value}: {text}");
        assert!(!text.contains(FAKE_TOKEN), "{text}");
        assert!(!text.contains("fake-one"), "{text}");
        assert!(!fixture.repo.join(".worktrees/issue-1").exists());
        assert!(!fixture.work.exists());
    }
}

#[test]
fn a_token_file_emptied_before_the_window_reads_it_starts_no_claude() {
    let fixture = Fixture::new("token-emptied");
    fixture.worktree("issue-1");
    let tmux = TMUX.replacen("new-window) ", "new-window) : > \"$FAKE/token\"; ", 1);
    executable(&fixture.root.join("bin/tmux"), &tmux);
    let file = fixture.root.join("token");
    write(&file, FAKE_TOKEN);
    fixture.project_env(&format!("WORKER_GH_TOKEN_FILE=\"{}\"\n", file.display()));
    fixture.launch(&["w5-1"]);
    assert_eq!(
        fixture.record(&file),
        "",
        "the window's file was not emptied"
    );
    assert_eq!(fixture.started_in(), "", "claude started");
}

#[test]
fn an_mcp_config_hides_the_gh_variables_while_no_token_file_is_set() {
    let fixture = Fixture::new("token-mcp-unset");
    fixture.worktree("issue-1");
    let mcp = r#"{"mcpServers":{"t":{"command":"x","args":["${GH_TOKEN}","${GH_CONFIG_DIR}"]}}}"#;
    fixture.project_env(&format!(
        "WORKER_MCP_CONFIG='{mcp}'\nWORKER_GH_TOKEN_FILE=\"\"\n"
    ));
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        settings["sandbox"]["credentials"]["envVars"],
        json!([{"name": "GH_CONFIG_DIR", "mode": "deny"}, {"name": "GH_TOKEN", "mode": "deny"}])
    );
}

const ENG: &str = "TRACKER_ID_PATTERN='ENG-[0-9]+'\n";

#[test]
fn a_recorded_pattern_launches_a_worker_for_a_matching_id() {
    let fixture = Fixture::new("pattern-match");
    fixture.worktree("issue-ENG-12");
    fixture.project_env(ENG);
    let out = fixture.launch(&["w5-ENG-12"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let prompt = fixture.record(&fixture.work.join("launch/w5-ENG-12.prompt.md"));
    for filled in [
        "Your issue is the tracker ticket `ENG-12`: read it as `docs/agents/issue-tracker.md` says",
        "It is not a GitHub issue",
        "write to your ticket `ENG-12` as `docs/agents/issue-tracker.md` says",
    ] {
        assert!(prompt.contains(filled), "no {filled:?} in {prompt}");
    }
    let set = format!(
        "-S {} set-option -w -t %7 @worker_title ENG-12",
        fixture.socket()
    );
    assert!(
        fixture.tmux_log().contains(&set),
        "{:?}",
        fixture.tmux_log()
    );
}

#[test]
fn a_recorded_pattern_is_held_to_the_prefixed_id() {
    let fixture = Fixture::new("pattern-prefixed");
    fixture.worktree("issue-12");
    fixture.project_env("TRACKER_ID_PATTERN='T-[0-9]+'\nWORKER_TRACKER_ID_PREFIX=T-\n");
    let out = fixture.launch(&["w5-12"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let prompt = fixture.record(&fixture.work.join("launch/w5-12.prompt.md"));
    for filled in [
        "tracker ticket `T-12`",
        "It is not GitHub issue #12",
        "write no `#12`",
    ] {
        assert!(prompt.contains(filled), "no {filled:?} in {prompt}");
    }
}

#[test]
fn a_ticket_id_the_record_does_not_allow_refuses_before_any_tmux_call() {
    let prefixed = "TRACKER_ID_PATTERN='T-[0-9]+'\nWORKER_TRACKER_ID_PREFIX=T-\n";
    for (at, (env, name, why)) in [
        ("", "w5-ENG-12", "the worker name must be"),
        // The pattern does not widen the id's shape, and the refusal says what the shape is.
        (
            "TRACKER_ID_PATTERN='[a-z0-9]{7}'\n",
            "w5-86c1abc",
            "a tracker id such as ENG-12",
        ),
        (ENG, "w5-OPS-12", "does not match TRACKER_ID_PATTERN"),
        (ENG, "w5-12", "does not match TRACKER_ID_PATTERN"),
        (prefixed, "w5-T-12", "N a number"),
        (
            "TRACKER_ID_PATTERN='('\n",
            "w5-12",
            "TRACKER_ID_PATTERN is no regex",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let fixture = Fixture::new(&format!("pattern-refused-{at}"));
        fixture.project_env(env);
        let out = fixture.launch(&[name]);
        assert_eq!(out.code, 2, "{name}: {}", out.text());
        assert!(out.stderr.contains(why), "{name}: {}", out.stderr);
        assert!(fixture.tmux_log().is_empty(), "{name} reached tmux");
    }
}

#[test]
fn an_mcp_config_leaves_the_bots_gh_folder() {
    let fixture = app_fixture("app-mcp");
    let mcp = r#"{"mcpServers":{"t":{"command":"x","args":["${GH_CONFIG_DIR}"]}}}"#;
    fixture.project_env(&format!("{APP}WORKER_MCP_CONFIG='{mcp}'\n"));
    let settings = fixture.settings(&["w5-1"]);
    let unset = settings["sandbox"]["credentials"]["envVars"].to_string();
    assert!(!unset.contains("GH_CONFIG_DIR"), "{unset}");
}

#[test]
fn a_worker_is_told_whom_to_ask_only_with_approvers_listed() {
    let fixture = app_fixture("app-approvers");
    let told = |settings: &str| {
        fixture.project_env(&format!("{APP}{settings}"));
        let out = run(&mut fixture.command(&["w5-1"]), "");
        assert_eq!(out.code, 0, "{}", out.text());
        fixture.record(&fixture.work.join("launch/w5-1.prompt.md"))
    };
    let prompt = told("GITHUB_APPROVERS=\"Alice, @bob\"\n");
    assert!(
        prompt.contains("comment on your issue and mention @alice @bob."),
        "{prompt}"
    );
    assert!(
        prompt.contains("only what the lead relays counts"),
        "{prompt}"
    );
    assert!(!told("").contains("mention @"));
}

#[test]
fn an_mcp_config_leaves_the_gh_variables_to_the_token_file() {
    let fixture = Fixture::new("token-mcp");
    fixture.worktree("issue-1");
    let file = fixture.root.join("token");
    write(&file, FAKE_TOKEN);
    let mcp = r#"{"mcpServers":{"t":{"command":"x","args":["${GH_TOKEN}","${GH_CONFIG_DIR}","${KEY}"]}}}"#;
    fixture.project_env(&format!(
        "WORKER_MCP_CONFIG='{mcp}'\nWORKER_GH_TOKEN_FILE=\"{}\"\n",
        file.display()
    ));
    let settings = fixture.settings(&["w5-1"]);
    assert_eq!(
        settings["sandbox"]["credentials"]["envVars"],
        json!([{"name": "KEY", "mode": "deny"}])
    );
}
