// Each test binary compiles its own copy of this module and uses only part of it.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Own a scratch directory and remove it on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("claude-hooks-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create the scratch directory");
        TempDir(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

// The environment is emptied because a test run started from a git hook inherits GIT_DIR,
// which would point every git call at the real repository, and because the hooks fall back
// to the environment for a key project.env leaves out.
fn isolated(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    command
}

/// Build a call of one hook subcommand, with no project dir and no user git config.
pub fn hook(subcommand: &str) -> Command {
    let mut command = isolated(env!("CARGO_BIN_EXE_claude-hooks"));
    command.arg(subcommand);
    command
}

/// Run the command with `stdin` as its input and collect its exit code and output.
pub fn run(command: &mut Command, stdin: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the hook");
    // A hook may exit before it reads its input, so a broken pipe here is not a failure.
    let _ = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(stdin.as_bytes());
    let out = child.wait_with_output().expect("wait for the hook");
    Output {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Run a fixture git command in `dir` and panic when it fails.
pub fn git(dir: &Path, args: &[&str]) {
    let out = isolated("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Write `text` to `path`, creating the parent directories.
pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent directory")).expect("create parents");
    std::fs::write(path, text).expect("write the fixture file");
}

impl Output {
    /// Join stdout and stderr, for a check on text that may land on either.
    pub fn text(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

/// Build a fixture git command in `dir`, for a call that may fail or whose output matters.
pub fn git_command(dir: &Path) -> Command {
    let mut command = isolated("git");
    command
        .arg("-C")
        .arg(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t");
    command
}

/// Run a fixture git command in `dir` and return its stdout without the trailing newline.
pub fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let out = run(git_command(dir).args(args), "");
    assert_eq!(out.code, 0, "git {args:?} failed: {}", out.stderr);
    out.stdout.trim_end_matches('\n').to_owned()
}

/// Write an executable script at `path`, for a stub on PATH or an installed git hook.
pub fn executable(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    write(path, text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .expect("mark the script executable");
}

/// Put `dirs` ahead of the inherited PATH, first one searched first.
pub fn path_with(dirs: &[&Path]) -> std::ffi::OsString {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let dirs = dirs.iter().map(|dir| dir.to_path_buf());
    std::env::join_paths(dirs.chain(std::env::split_paths(&inherited))).expect("join PATH")
}

/// Build the PreToolUse payload of a Bash call made from `cwd`.
pub fn bash_payload(cwd: &str, command: &str) -> String {
    serde_json::json!({"tool_input": {"command": command}, "cwd": cwd}).to_string()
}

/// Name a PreToolUse decision: "none", "ask", or the exit code or output that is neither.
pub fn decision(out: &Output) -> String {
    if out.code != 0 {
        return format!("exit {}", out.code);
    }
    if out.stdout.is_empty() {
        return "none".to_owned();
    }
    let output: serde_json::Value = serde_json::from_str(&out.stdout).unwrap_or_default();
    if output["hookSpecificOutput"]["permissionDecision"] == "ask" {
        "ask".to_owned()
    } else {
        format!("other: {}", out.stdout)
    }
}

/// Assert what `gate` decides for a Bash call, and that its output holds `reason`.
pub fn expect_decision(gate: &mut Command, want: &str, cwd: &str, command: &str, reason: &str) {
    let out = run(gate, &bash_payload(cwd, command));
    assert_eq!(decision(&out), want, "command: {command:?}");
    assert!(
        out.stdout.contains(reason),
        "command: {command:?}: want a reason holding {reason:?}, got {}",
        out.stdout
    );
}

/// Build one posted review round, as `gh pr view --json reviews` lists it.
pub fn review(submitted_at: &str, oid: &str) -> serde_json::Value {
    serde_json::json!({
        "author": {"login": "github-actions"},
        "submittedAt": submitted_at,
        "commit": {"oid": oid},
        "body": "## Claude code review\n\nNo issues found.",
    })
}

/// Build the GraphQL reply for a head: its claude-review status and one thread per `resolved`.
pub fn head_state(state: &str, description: &str, resolved: &[bool]) -> serde_json::Value {
    let threads: Vec<_> = resolved
        .iter()
        .map(|resolved| serde_json::json!({"isResolved": resolved}))
        .collect();
    serde_json::json!({"data": {"repository": {
        "pullRequest": {"reviewThreads": {"totalCount": threads.len(), "nodes": threads}},
        "object": {"status": {"context": {"state": state, "description": description}}},
    }}})
}

pub const PR_HEAD: &str = "abcdef1234567890abcdef1234567890abcdef12";

/// One pull request, #1 on `feature/issue-1`, that passes every check until a test edits it.
pub struct ReadyCheck {
    pub tmp: TempDir,
    pub pr: serde_json::Value,
    pub state: serde_json::Value,
}

impl ReadyCheck {
    /// Build the fixture with a `gh` stub that serves `gh/pr-view-<n>.json` and
    /// `gh/graphql-<n>.json`, fails on a missing one, and logs each call to `gh/calls`.
    pub fn new(test: &str) -> ReadyCheck {
        let tmp = TempDir::new(test);
        git(tmp.path(), &["init", "-q", "repo"]);
        let fixtures = tmp.path().join("gh");
        std::fs::create_dir_all(&fixtures).expect("create the gh fixture directory");
        let script = format!(
            r#"#!/bin/sh
cd '{}' || exit 1
printf '%s\n' "$*" >> calls
case "$1 $2" in
  "pr view") file=pr-view-$3.json ;;
  "api graphql") for arg in "$@"; do case "$arg" in n=*) file=graphql-${{arg#n=}}.json ;; esac; done ;;
esac
[ -f "$file" ] || {{ echo "no fixture for gh $1 $2" >&2; exit 1; }}
cat "$file"
"#,
            fixtures.display()
        );
        executable(&tmp.path().join("bin/gh"), &script);
        ReadyCheck {
            tmp,
            pr: serde_json::json!({
                "number": 1,
                "state": "OPEN",
                "isDraft": false,
                "headRefName": "feature/issue-1",
                "headRefOid": PR_HEAD,
                "mergeStateStatus": "CLEAN",
                "statusCheckRollup": [],
                "reviews": [review("2026-10-29T10:00:00Z", PR_HEAD)],
                "title": "feat: a change",
                "body": "## Goal\n\nShip it.\n\n## What changed\n\n- A file.\n\n## Done\n\n- [x] It works: a test.\n\nProof: test: it_works\n\n## Merge danger\n\nNone.\n",
            }),
            state: head_state("SUCCESS", "no blocking issues", &[]),
        }
    }

    pub fn check_args(&self, args: &[&str]) -> Output {
        write(
            &self.tmp.path().join("gh/pr-view-1.json"),
            &self.pr.to_string(),
        );
        write(
            &self.tmp.path().join("gh/graphql-1.json"),
            &self.state.to_string(),
        );
        let mut command = hook("ready-check");
        command
            .args(args)
            .current_dir(self.tmp.path().join("repo"))
            .env("PATH", path_with(&[&self.tmp.path().join("bin")]));
        run(&mut command, "")
    }

    pub fn check(&self) -> Output {
        self.check_args(&["1"])
    }

    /// Run the check and return the lines of one check, in order.
    pub fn rows(&self, check: &str) -> Vec<String> {
        let out = self.check();
        out.stdout
            .lines()
            .filter(|line| line.split(' ').nth(1) == Some(&format!("{check}:")))
            .map(str::to_owned)
            .collect()
    }

    pub fn with_checks(mut self, rollup: serde_json::Value) -> ReadyCheck {
        self.pr["statusCheckRollup"] = rollup;
        self
    }

    pub fn with_status(mut self, state: &str, description: &str) -> ReadyCheck {
        self.state = head_state(state, description, &[]);
        self
    }

    pub fn waive(&self, branches: &str) {
        write(&self.tmp.path().join("repo/.git/size-waiver"), branches);
    }
}
