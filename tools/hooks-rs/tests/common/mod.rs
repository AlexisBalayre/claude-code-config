// Each test binary compiles its own copy of this module and uses only part of it.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::RwLock;

pub const TEMPLATE: &str = "AlexisBalayre/claude-code-config";

/// Three kinds of tree hold the tests that ask this:
/// - a tree with no `plugins/guards/PIN`, such as one that holds the plugins only under
///   `vendor/claude-code-config/`, has no plugin to check;
/// - a "Use this template" copy holds the plugin but is no longer the template: its owner edits
///   the settings, and a release tag of the same name there is the copy's own, which the
///   `origin` remote tells, or with none the template's files under `vendor/claude-code-config/`;
/// - the template itself, and the lead's verify checkout. That checkout is a worktree of a bare
///   store made by `git init`, fetched by URL with no `git remote add`, so it has no `origin` at
///   all and no tags.
pub fn is_a_copy() -> bool {
    !Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins/guards/PIN")
        .is_file()
}

/// Whether the tree at `root` can be the template: its `origin` names the template, in its https or
/// ssh form, or it has no `origin` and no `vendor/claude-code-config/`.
pub fn may_be_the_template(root: &Path) -> bool {
    let out = git_command(root)
        .args(["remote", "get-url", "origin"])
        .output()
        .expect("run git");
    if !out.status.success() {
        return !root.join("vendor/claude-code-config").is_dir();
    }
    let url = String::from_utf8_lossy(&out.stdout);
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    url.ends_with(&format!("github.com/{TEMPLATE}"))
        || url.ends_with(&format!("github.com:{TEMPLATE}"))
}

/// Whether this tree is the template itself. A partial copy may take no `.claude-plugin/`, and
/// `template-sync` puts `skeleton/` under `vendor/`.
pub fn is_the_template() -> bool {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    !is_a_copy()
        && root.join(".claude-plugin").is_dir()
        && root.join("skeleton").is_dir()
        && may_be_the_template(&root)
}

/// A child forked while a file is open for writing holds that descriptor until it execs, and
/// running the file in that time fails with "Text file busy". `run`, `git` and `spawning` hold
/// the read side, so none of them forks while `writing_executable` has a file open. The lock
/// is per test binary, since another binary is another process: worker_launch, ensure_deps
/// and ready_check_ci send every spawn through one of them, and the binaries that have not
/// flaked keep their direct spawns.
static OPEN_FOR_WRITE: RwLock<()> = RwLock::new(());

/// Spawn through `start`, which forks a child that may run a file a test wrote.
pub fn spawning<T>(start: impl FnOnce() -> T) -> T {
    let _guard = OPEN_FOR_WRITE.read().unwrap_or_else(|e| e.into_inner());
    start()
}

/// Run `write`, which creates a file that a test will execute, with no spawn in flight.
pub fn writing_executable<T>(write: impl FnOnce() -> T) -> T {
    let _guard = OPEN_FOR_WRITE.write().unwrap_or_else(|e| e.into_inner());
    write()
}

/// Own a scratch directory and remove it on drop.
pub struct TempDir(PathBuf);

/// Numbers each directory, so two tests in one process never share one, whatever their names.
static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        // A short prefix: a unix socket path holds 103 bytes on macOS, and the tests that start a
        // real tmux put one under this directory.
        let path = std::env::temp_dir().join(format!("ch-{}-{n}-{name}", std::process::id()));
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
// to the environment for a key project.env leaves out. TMPDIR stays: a worker's sandbox refuses the
// temp folder the hooks would use without it.
pub fn isolated(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .envs(std::env::var_os("TMPDIR").map(|dir| ("TMPDIR", dir)));
    command
}

/// What a worker's sandbox refuses that some tests cannot do without.
pub enum Refused {
    ClaudeSettings,
    UnixSocket,
    Sandbox,
}

/// Whether this test must be left unrun: only in a worker's own run, never in CI, and only once
/// the operation has been tried and refused. It says so on the real stderr, which the test harness
/// does not capture, since it reports a test that returns early as passed.
pub fn sandbox_refuses(refused: Refused) -> bool {
    let worker = std::env::var_os("AGENT_WORKER").is_some_and(|worker| !worker.is_empty());
    if !worker || std::env::var_os("CI").is_some() {
        return false;
    }
    let dir = TempDir::new("probe");
    let (operation, tried) = match refused {
        Refused::ClaudeSettings => {
            let claude = dir.path().join(".claude");
            std::fs::create_dir(&claude).expect("make the probe directory");
            (
                "writing .claude/settings.json",
                std::fs::write(claude.join("settings.json"), "{}\n"),
            )
        }
        Refused::UnixSocket => (
            "binding a unix socket",
            std::os::unix::net::UnixListener::bind(dir.path().join("s")).map(drop),
        ),
        // macOS applies no sandbox inside another.
        Refused::Sandbox => (
            "a second sandbox",
            Command::new("/usr/bin/sandbox-exec")
                .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
                .stderr(Stdio::null())
                .status()
                .and_then(|status| match status.code() {
                    Some(71) => Err(std::io::ErrorKind::PermissionDenied.into()),
                    _ => Ok(()),
                }),
        ),
    };
    let denied = tried.is_err_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied);
    if denied {
        let test = std::thread::current();
        let name = test.name().unwrap_or("a test");
        // One write, so the harness's own lines cannot land inside it.
        let line = format!("SKIPPED {name}: the sandbox refuses {operation}\n");
        std::io::stderr()
            .write_all(line.as_bytes())
            .expect("say the test is skipped");
    }
    denied
}

/// Whether this run is itself inside a sandbox that takes no second one. It says so on the real
/// stderr, where `verify` counts it.
pub fn nested() -> bool {
    inside_verify() || sandbox_refuses(Refused::Sandbox)
}

/// Whether `verify`'s sandbox holds this run. A test that needs a run with nothing around it, as
/// one with a stand-in for the sandbox tool does, is left unrun there.
pub fn inside_verify() -> bool {
    let inside = std::env::var_os("VERIFY_SANDBOXED").is_some();
    let skip = inside && std::env::var_os("CI").is_none();
    if skip {
        std::io::stderr()
            .write_all(b"SKIPPED containment: this run is already inside verify's sandbox\n")
            .expect("say the test is skipped");
    }
    skip
}

/// Build a call of one hook subcommand, with no project dir and no user git config.
pub fn hook(subcommand: &str) -> Command {
    let mut command = isolated(env!("CARGO_BIN_EXE_claude-hooks"));
    command.arg(subcommand);
    command
}

/// What each hook of the guards plugin starts with, `pin-check` aside.
pub const HOOK_PREFIX: &str = "\"$CLAUDE_PROJECT_DIR\"/.claude/bin/claude-hooks ";

/// The one hook with a shell test before the binary: a worktree gets the binary without its tag,
/// and `setup.sh` writes none, so with no tag file it skips a linked worktree and a project that
/// holds the hooks crate.
pub const PIN_CHECK: &str = r#"[ ! -e "$CLAUDE_PROJECT_DIR"/.claude/bin/claude-hooks.tag ] && { [ -d "$CLAUDE_PROJECT_DIR"/tools/hooks-rs ] || grep -qs /worktrees/ "$CLAUDE_PROJECT_DIR"/.git; } || "$CLAUDE_PROJECT_DIR"/.claude/bin/claude-hooks pin-check "${CLAUDE_PLUGIN_ROOT}"/PIN"#;

/// The subcommand a hook of the guards plugin runs; panics on any other command.
pub fn hook_name(command: &str) -> &str {
    if command == PIN_CHECK {
        return "pin-check";
    }
    command
        .strip_prefix(HOOK_PREFIX)
        .unwrap_or_else(|| panic!("{command} does not run the binary"))
}

/// Run the command with `stdin` as its input and collect its exit code and output.
pub fn run(command: &mut Command, stdin: &str) -> Output {
    let mut child = {
        let _guard = OPEN_FOR_WRITE.read().unwrap_or_else(|e| e.into_inner());
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn the hook")
    };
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
    // The guard covers the fork only, as in `run`: the wait would hold off a writer for no reason.
    let child = {
        let _guard = OPEN_FOR_WRITE.read().unwrap_or_else(|e| e.into_inner());
        isolated("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn git")
    };
    let out = child.wait_with_output().expect("wait for git");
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
    writing_executable(|| {
        write(path, text);
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("mark the script executable");
    });
}

/// The git on PATH, for a wrapper script that runs it.
pub fn find_git() -> PathBuf {
    find_on_path("git")
}

/// The `tool` on PATH.
pub fn find_on_path(tool: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join(tool))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("{tool} on PATH"))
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

/// Name a PreToolUse decision: "none", "ask", "deny", or the exit code or output that is none
/// of them.
pub fn decision(out: &Output) -> String {
    if out.code != 0 {
        return format!("exit {}", out.code);
    }
    if out.stdout.is_empty() {
        return "none".to_owned();
    }
    let output: serde_json::Value = serde_json::from_str(&out.stdout).unwrap_or_default();
    match output["hookSpecificOutput"]["permissionDecision"].as_str() {
        Some(decision @ ("ask" | "deny")) => decision.to_owned(),
        _ => format!("other: {}", out.stdout),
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

/// The worker the worker-permission tests run as, on issue 12.
pub const WORKER: &str = "w5-12";

/// What the worker-permission hook decided, with the message of a deny and the input an allow
/// puts in place of the call's own.
pub struct Verdict {
    pub behavior: String,
    pub message: String,
    pub input: serde_json::Value,
}

impl Verdict {
    /// The request id a refusal names when a grant can follow it, or "" when it names none.
    pub fn id(&self) -> &str {
        self.message
            .split_once("request ")
            .and_then(|(_, rest)| rest.get(..64))
            .filter(|id| id.bytes().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or("")
    }
}

/// Read the decision a PermissionRequest hook printed; no output reads as an empty verdict.
pub fn verdict(out: &Output) -> Verdict {
    let printed: serde_json::Value = serde_json::from_str(&out.stdout).unwrap_or_default();
    let decision = &printed["hookSpecificOutput"]["decision"];
    Verdict {
        behavior: decision["behavior"].as_str().unwrap_or("").to_owned(),
        message: decision["message"].as_str().unwrap_or("").to_owned(),
        input: decision["updatedInput"].clone(),
    }
}

/// Hold the lead's state directory, for the worker-permission hook and the grant command.
pub struct Lead {
    pub tmp: TempDir,
}

impl Lead {
    // The hook grants a Bash call only from inside a checkout and binds it to the checkout's
    // files, so the scratch directory is one that leaves out the state the hook itself writes.
    pub fn new(test: &str) -> Lead {
        let tmp = TempDir::new(test);
        git(tmp.path(), &["init", "-q"]);
        write(&tmp.path().join(".git/info/exclude"), "state/\n");
        Lead { tmp }
    }

    pub fn state(&self) -> PathBuf {
        self.tmp.path().join("state")
    }

    /// Build the hook of the session `worker`, with the fixture's state directory.
    pub fn hook(&self, worker: &str) -> Command {
        let mut command = hook("worker-permission");
        command
            .env("AGENT_WORKER", worker)
            .env("AGENT_WORK", self.state());
        command
    }

    /// Ask the hook, as `worker`, about a call of `tool` made from `cwd`.
    pub fn ask_as(
        &self,
        worker: &str,
        cwd: &Path,
        tool: &str,
        input: serde_json::Value,
    ) -> Verdict {
        let payload = serde_json::json!({
            "session_id": "s",
            "cwd": cwd,
            "permission_mode": "default",
            "hook_event_name": "PermissionRequest",
            "tool_name": tool,
            "tool_input": input,
        });
        verdict(&run(&mut self.hook(worker), &payload.to_string()))
    }

    /// Ask the hook about a Bash call of the test worker.
    pub fn bash(&self, cwd: &Path, command: &str) -> Verdict {
        let input = serde_json::json!({"command": command, "description": "d"});
        self.ask_as(WORKER, cwd, "Bash", input)
    }

    /// Run `claude-hooks grant <verb> <id>` on the fixture's state directory.
    pub fn grant(&self, verb: &str, id: &str) -> Output {
        let mut command = hook("grant");
        command.args([verb, id]).env("AGENT_WORK", self.state());
        run(&mut command, "")
    }

    /// Give `repo` an origin whose trunk is its HEAD, which a push grant reads.
    pub fn origin(&self, repo: &Path) {
        let origin = self.tmp.path().join("origin.git").display().to_string();
        git(self.tmp.path(), &["init", "-q", "--bare", "origin.git"]);
        git(repo, &["remote", "add", "origin", &origin]);
        git(repo, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    }

    /// Grant the request `id` from inside `repo`, as a push grant reads its checkout.
    pub fn allow_in(&self, repo: &Path, id: &str) {
        let mut command = hook("grant");
        command
            .args(["allow", id])
            .current_dir(repo)
            .env("AGENT_WORK", self.state());
        let out = run(&mut command, "");
        assert_eq!(out.code, 0, "{}", out.text());
    }

    /// Count the recorded requests.
    pub fn requests(&self) -> usize {
        std::fs::read_dir(self.state().join("requests")).map_or(0, |entries| entries.count())
    }

    /// Read the record of the request `id`.
    pub fn request(&self, id: &str) -> serde_json::Value {
        let file = self.state().join(format!("requests/{id}.json"));
        let text = std::fs::read_to_string(file).expect("a recorded request");
        serde_json::from_str(&text).expect("a request that is JSON")
    }

    /// Add a repository `name` with one commit on `branch`, and return its path.
    pub fn repo(&self, name: &str, branch: &str) -> PathBuf {
        let repo = self.tmp.path().join(name);
        git(self.tmp.path(), &["init", "-q", "-b", branch, name]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
        repo
    }

    /// Assert each Bash call is refused with a recorded request a grant can follow.
    pub fn assert_grant_route(&self, cwd: &Path, commands: &[&str]) {
        for command in commands {
            let verdict = self.bash(cwd, command);
            assert_eq!(verdict.behavior, "deny", "command: {command:?}");
            assert!(
                !verdict.id().is_empty(),
                "command: {command:?}: want a request id, got {}",
                verdict.message
            );
        }
    }

    /// Assert each Bash call is refused for `reason`, with no request for a grant to follow.
    pub fn assert_no_grant_route(&self, cwd: &Path, commands: &[&str], reason: &str) {
        for command in commands {
            let verdict = self.bash(cwd, command);
            assert_eq!(verdict.behavior, "deny", "command: {command:?}");
            assert!(
                verdict.message.contains(reason),
                "command: {command:?}: want a refusal holding {reason:?}, got {}",
                verdict.message
            );
        }
        assert_eq!(
            self.requests(),
            0,
            "a call with no grant route was recorded"
        );
    }
}

/// Set the file's mtime `minutes` into the past.
pub fn age(file: &Path, minutes: u64) {
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(minutes * 60);
    std::fs::File::options()
        .write(true)
        .open(file)
        .and_then(|file| file.set_modified(then))
        .expect("age the file");
}

/// Own a real tmux server on a socket, with a detached `workers` session, and kill it on drop.
pub struct TmuxServer {
    tmux: PathBuf,
    socket: PathBuf,
}

impl TmuxServer {
    /// Start the server on `socket` with `path` as its PATH, which its windows inherit, or
    /// return None where tmux is not installed.
    pub fn start(socket: &Path, path: &std::ffi::OsStr) -> Option<TmuxServer> {
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let Some(tmux) = std::env::split_paths(&inherited)
            .map(|dir| dir.join("tmux"))
            .find(|tmux| tmux.is_file())
        else {
            // A skip no log shows would leave these cases unrun on every CI runner.
            assert!(
                std::env::var_os("CI").is_none(),
                "tmux is not installed on this CI runner"
            );
            return None;
        };
        if sandbox_refuses(Refused::UnixSocket) {
            return None;
        }
        let server = TmuxServer {
            tmux,
            socket: socket.to_path_buf(),
        };
        // macOS has no pipe2, so this spawn can inherit a pipe another test thread is opening.
        // The server would hold it for its whole life, and that thread's read would never end:
        // the shell closes every such descriptor before tmux starts. The shell is bash because
        // dash reads `exec 10>&-` as a command named 10.
        let close = r#"fd=3; while [ $fd -lt 256 ]; do eval "exec $fd>&-"; fd=$((fd + 1)); done; exec "$@""#;
        let started = run(
            Command::new("bash")
                .args(["-c", close, "bash"])
                .arg(&server.tmux)
                .arg("-S")
                .arg(socket)
                .args(["-f", "/dev/null", "new-session", "-d", "-s", "workers"])
                .args(["-x", "200", "-y", "50"])
                .env("PATH", path),
            "",
        );
        assert_eq!(started.code, 0, "tmux new-session: {}", started.stderr);
        Some(server)
    }

    /// Run a tmux command on the server that must succeed, and return its stdout without the
    /// trailing newline.
    pub fn tmux(&self, args: &[&str]) -> String {
        let out = run(
            Command::new(&self.tmux)
                .arg("-S")
                .arg(&self.socket)
                .args(args),
            "",
        );
        assert_eq!(out.code, 0, "tmux {args:?} failed: {}", out.stderr);
        out.stdout.trim_end_matches('\n').to_owned()
    }
}

impl Drop for TmuxServer {
    fn drop(&mut self) {
        let _ = spawning(|| {
            Command::new(&self.tmux)
                .arg("-S")
                .arg(&self.socket)
                .arg("kill-server")
                .output()
        });
    }
}

/// Wait up to five seconds for the file to hold a line, then return its text.
pub fn wait_for_line(path: &Path) -> String {
    for _ in 0..50 {
        if std::fs::read_to_string(path).is_ok_and(|text| text.contains('\n')) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::fs::read_to_string(path).unwrap_or_default()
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

/// Install a `gh` stub in `<dir>/bin` that serves the fixture its arguments name from
/// `<dir>/gh` (`pr-view-<n>.json`, `pr-list.json`, `graphql-<n>.json`), fails on a missing
/// one, and logs each call to `<dir>/gh/calls`.
pub fn fake_gh(dir: &Path) {
    let fixtures = dir.join("gh");
    std::fs::create_dir_all(&fixtures).expect("create the gh fixture directory");
    let script = format!(
        r#"#!/bin/sh
cd '{}' || exit 1
printf '%s\n' "$*" >> calls
case "$1 $2" in
  "pr view") file=pr-view-$3.json ;;
  "pr list") file=pr-list.json ;;
  "api graphql") for arg in "$@"; do case "$arg" in n=*) file=graphql-${{arg#n=}}.json ;; esac; done ;;
  "api repos/{{owner}}/{{repo}}/contents/.claude/project.env") file=profile.json ;;
esac
[ -f "$file" ] || {{ echo "no fixture for gh $1 $2" >&2; exit 1; }}
cat "$file"
"#,
        fixtures.display()
    );
    executable(&dir.join("bin/gh"), &script);
}

/// Build the PR JSON of a pull request every ready-check row passes, reviewed once on `head`.
pub fn ready_pr(number: u64, head: &str) -> serde_json::Value {
    serde_json::json!({
        "number": number,
        "state": "OPEN",
        "isDraft": false,
        "isCrossRepository": false,
        "headRefName": format!("feature/issue-{number}"),
        "headRefOid": head,
        "mergeStateStatus": "CLEAN",
        "reviews": [review("2026-10-29T10:00:00Z", head)],
        "title": "feat: a change",
        "body": "## Goal\n\nShip it.\n\n## What changed\n\n- A file.\n\n## Done\n\n- [x] It works: a test.\n\n## Merge danger\n\nNone.\n\nCloses #1\n\nProof: test: it_works\n",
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
        "object": {"status": {"context": {
            "state": state,
            "description": description,
            "targetUrl": "https://github.com/o/r/actions/runs/1?pr=1",
        }}},
    }}})
}

/// The bot's summary comment, as GitHub lists it, for a round posted `at` on `oid`.
pub fn summary(round: u64, at: &str, oid: &str) -> serde_json::Value {
    serde_json::json!({
        "author": {"__typename": "Bot", "login": "github-actions"},
        "editor": {"login": "github-actions"},
        "body": format!(
            "<!-- claude-review-summary -->\n<!-- review-round:{{\"sha\":\"{oid}\",\"round\":{round},\"at\":\"{at}\"}} -->\n## Claude code review"
        ),
    })
}

/// The bot's resolved inline comment on finding `id`, with a 👎 from each of `by`.
pub fn thread(id: &str, by: &[&str]) -> serde_json::Value {
    let reactions: Vec<_> = by
        .iter()
        .map(|login| serde_json::json!({"user": {"login": login}}))
        .collect();
    let fp = "3".repeat(32);
    serde_json::json!({"isResolved": true, "comments": {"nodes": [{
        "author": {"__typename": "Bot", "login": "github-actions"},
        "editor": null,
        "body": format!("<!-- review-finding:{{\"id\":\"{id}\",\"fp\":\"{fp}\"}} -->\n**important**"),
        "reactions": {"nodes": reactions},
    }]}})
}

/// Give a `head_state` reply the inline `threads` and a summary comment on `head` that counts
/// `ids` on `sha`.
pub fn count_findings(
    state: &mut serde_json::Value,
    head: &str,
    sha: &str,
    ids: &[&str],
    threads: &[serde_json::Value],
) {
    let mut comment = summary(1, "2026-10-29T10:00:00Z", head);
    // Later than `ready_pr`'s review round, which reads as one that fell back.
    let record = serde_json::json!({"sha": sha, "ids": ids, "at": "2026-10-29T10:00:01Z"});
    let body = comment["body"].as_str().expect("a body");
    comment["body"] = format!("{body}\n<!-- review-counted:{record} -->").into();
    let pull = &mut state["data"]["repository"]["pullRequest"];
    pull["comments"] = serde_json::json!({"nodes": [comment]});
    pull["reviewThreads"] = serde_json::json!({"totalCount": threads.len(), "nodes": threads});
}

/// Give a `head_state` reply the check runs of `rollup`, every one of them listed.
pub fn with_checks(mut state: serde_json::Value, rollup: serde_json::Value) -> serde_json::Value {
    let total = rollup.as_array().map_or(0, Vec::len);
    state["data"]["repository"]["object"]["statusCheckRollup"] =
        serde_json::json!({"contexts": {"totalCount": total, "nodes": rollup}});
    state
}

pub const PR_HEAD: &str = "abcdef1234567890abcdef1234567890abcdef12";

/// One pull request, #1 on `feature/issue-1`, that passes every check until a test edits it.
pub struct ReadyCheck {
    pub tmp: TempDir,
    pub pr: serde_json::Value,
    pub state: serde_json::Value,
}

impl ReadyCheck {
    pub fn new(test: &str) -> ReadyCheck {
        let tmp = TempDir::new(test);
        git(tmp.path(), &["init", "-q", "repo"]);
        fake_gh(tmp.path());
        ReadyCheck {
            tmp,
            pr: ready_pr(1, PR_HEAD),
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
        self.state = with_checks(self.state, rollup);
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

/// A checkout with a bare origin, a `gh` stub, an agent-work directory and the branch
/// `feature/issue-1`, one commit past the trunk, for the board's open PR #1.
pub struct LeadRepo {
    pub tmp: TempDir,
    pub repo: PathBuf,
    pub head: String,
}

impl LeadRepo {
    pub fn new(test: &str) -> LeadRepo {
        let tmp = TempDir::new(test);
        let repo = tmp.path().join("repo");
        let origin = tmp.path().join("origin.git").display().to_string();
        git(
            tmp.path(),
            &["init", "-q", "--bare", "-b", "main", "origin.git"],
        );
        git(tmp.path(), &["init", "-q", "-b", "main", "repo"]);
        git(&repo, &["remote", "add", "origin", &origin]);
        write(&repo.join("f"), "a\n");
        git(&repo, &["add", "f"]);
        git(&repo, &["commit", "-qm", "a"]);
        git(&repo, &["push", "-q", "origin", "main"]);
        git(&repo, &["checkout", "-q", "-b", "feature/issue-1"]);
        write(&repo.join("g"), "pr\n");
        git(&repo, &["add", "g"]);
        git(&repo, &["commit", "-qm", "g"]);
        let head = git_stdout(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-q", "main"]);
        fake_gh(tmp.path());
        LeadRepo { tmp, repo, head }
    }

    /// Serve `prs` as the open pull requests, each with `state` as its head state,
    /// the link of `head_state`'s status naming the PR served.
    pub fn serve(&self, prs: &[serde_json::Value], state: &serde_json::Value) {
        let fixtures = self.tmp.path().join("gh");
        write(
            &fixtures.join("pr-list.json"),
            &serde_json::json!(prs).to_string(),
        );
        for pr in prs {
            let own = state
                .to_string()
                .replace("?pr=1\"", &format!("?pr={}\"", pr["number"]));
            write(
                &fixtures.join(format!("graphql-{}.json", pr["number"])),
                &own,
            );
            write(
                &fixtures.join(format!("pr-view-{}.json", pr["number"])),
                &serde_json::json!({"reviews": pr["reviews"]}).to_string(),
            );
        }
    }

    pub fn handoff(&self, file: &str, text: &str) {
        write(&self.tmp.path().join("work/handoffs").join(file), text);
    }

    /// Run the board with the fixture's agent-work directory.
    pub fn board(&self, args: &[&str]) -> Output {
        run(&mut self.board_command(args), "")
    }

    pub fn board_command(&self, args: &[&str]) -> Command {
        let mut command = hook("board");
        command
            .args(args)
            .current_dir(&self.repo)
            .env("PATH", path_with(&[&self.tmp.path().join("bin")]))
            .env("AGENT_WORK", self.tmp.path().join("work"));
        command
    }

    /// Run the board and return the row that starts with `label`.
    pub fn row(&self, label: &str) -> String {
        let out = self.board(&[]);
        out.stdout
            .lines()
            .find(|line| line.starts_with(label))
            .unwrap_or_else(|| panic!("no {label} row in: {}", out.text()))
            .to_owned()
    }
}

/// Point `repo`'s git directory at a copy of itself through a `commondir` file, which git
/// follows for the config, the refs and the objects.
pub fn plant_commondir(repo: &Path) {
    let copy = repo
        .parent()
        .expect("a parent directory")
        .join("planted.git");
    let copied = spawning(|| {
        Command::new("cp")
            .arg("-R")
            .arg(repo.join(".git"))
            .arg(&copy)
            .status()
    })
    .expect("spawn cp");
    assert!(copied.success(), "copy the repository");
    write(
        &repo.join(".git/commondir"),
        &format!("{}\n", copy.display()),
    );
}

/// The bytes of a hex object id.
pub fn raw_id(id: &str) -> Vec<u8> {
    (0..id.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&id[at..at + 2], 16).expect("a hex id"))
        .collect()
}

/// The offset of chunk `id` in a commit-graph or multi-pack-index file, whose seventh byte
/// counts the chunks and whose table at `table` holds an id and an offset for each.
pub fn chunk(bytes: &[u8], table: usize, id: &[u8]) -> usize {
    let entry = bytes[table..]
        .chunks(12)
        .take(usize::from(bytes[6]))
        .find(|entry| entry.starts_with(id))
        .expect("the chunk");
    u64::from_be_bytes(entry[4..].try_into().expect("an offset")) as usize
}

/// Replace the tree the commit-graph file `graph` records for `commit`.
pub fn forge_graph_tree(graph: &Path, commit: &str, tree: &str) {
    let mut bytes = std::fs::read(graph).expect("read the commit-graph");
    // The chunk table follows an 8-byte header.
    let (ids, data) = (chunk(&bytes, 8, b"OIDL"), chunk(&bytes, 8, b"CDAT"));
    // A commit's data is its tree's id, two parents and a date: 36 bytes.
    let at = data + position(&bytes, ids, commit) * 36;
    bytes[at..at + 20].copy_from_slice(&raw_id(tree));
    overwrite(graph, bytes);
}

/// The index of `id` in the list of object ids at `ids`.
pub fn position(bytes: &[u8], ids: usize, id: &str) -> usize {
    let wanted = raw_id(id);
    bytes[ids..]
        .chunks(20)
        .position(|found| found == wanted.as_slice())
        .expect("the object in the list")
}

/// Rewrite a file git leaves read-only.
pub fn overwrite(file: &Path, bytes: Vec<u8>) {
    std::fs::remove_file(file).expect("remove the file");
    std::fs::write(file, bytes).expect("write the file");
}

/// The file of the loose object `id` under the object directory `objects`.
pub fn loose(objects: &Path, id: &str) -> PathBuf {
    objects.join(&id[..2]).join(&id[2..])
}

/// Put the bytes of the loose object `source` under the id `target` in `repo`'s store, as a
/// worker can: git rehashes none of what it walks to.
pub fn forge_object(repo: &Path, target: &str, source: &str) {
    let objects = repo.join(".git/objects");
    let bytes = std::fs::read(loose(&objects, source)).expect("read the source object");
    overwrite(&loose(&objects, target), bytes);
}

/// Stage a nested repository `sub` in `tree` as a gitlink whose own config runs a core.fsmonitor
/// script, as a worker can, and return the file the script creates each time git runs it.
pub fn planted_submodule(tree: &Path) -> PathBuf {
    let sub = tree.join("sub");
    let marker = tree.parent().expect("a parent directory").join("sub-ran");
    git(tree, &["init", "-q", "sub"]);
    write(&sub.join("f"), "x\n");
    git(&sub, &["add", "f"]);
    git(&sub, &["commit", "-qm", "sub"]);
    let script = tree
        .parent()
        .expect("a parent directory")
        .join("sub-fsmonitor.sh");
    executable(
        &script,
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    );
    git(
        &sub,
        &[
            "config",
            "core.fsmonitor",
            script.to_str().expect("a utf-8 path"),
        ],
    );
    git(tree, &["add", "sub"]);
    run(git_command(tree).args(["diff", "HEAD", "--name-only"]), "");
    assert!(marker.exists(), "the planted fsmonitor did not run");
    std::fs::remove_file(&marker).expect("reset the marker");
    marker
}

/// The lines of the workflow step `name`, up to the next step.
pub fn step(workflow: &str, name: &str) -> Vec<String> {
    let header = format!("- name: {name}");
    let lines: Vec<_> = workflow
        .lines()
        .skip_while(|line| line.trim() != header)
        .skip(1)
        .take_while(|line| !line.starts_with("      - "))
        .map(str::to_owned)
        .collect();
    assert!(!lines.is_empty(), "no step named {name}");
    lines
}

/// The script of the workflow step `name`.
pub fn step_script(workflow: &str, name: &str) -> String {
    let script: Vec<_> = step(workflow, name)
        .into_iter()
        // The script may carry a YAML anchor, as `run: &scope |`.
        .skip_while(|line| {
            let line = line.trim();
            !(line == "run: |" || line.starts_with("run: &") && line.ends_with(" |"))
        })
        .skip(1)
        .collect();
    assert!(!script.is_empty(), "no script in the step {name}");
    script.join("\n")
}

pub fn hooks_workflow() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/hooks-rs.yml");
    std::fs::read_to_string(path).expect("read the Hooks workflow")
}

/// Run the Hooks workflow's Scope step on `base`..HEAD of `repo`, from the job's directory and
/// with the runner's default shell flags, and say whether it found the PR untouched.
pub fn hooks_scope(repo: &Path, base: &str) -> (Output, bool) {
    let tmp = TempDir::new("hooks-scope");
    let output = tmp.path().join("output");
    let out = run(
        isolated("bash")
            .args(["-e", "-c", &step_script(&hooks_workflow(), "Scope")])
            .current_dir(repo.join("tools/hooks-rs"))
            .env("BASE", base)
            .env("HEAD_SHA", "HEAD")
            .env("GITHUB_OUTPUT", &output),
        "",
    );
    let untouched = std::fs::read_to_string(output).is_ok_and(|text| text == "untouched=true\n");
    (out, untouched)
}

/// Commit `file` with `text` in the checkout `dir`.
pub fn commit(dir: &Path, file: &str, text: &str) {
    write(&dir.join(file), text);
    git(dir, &["add", "-f", file]);
    git(dir, &["commit", "-qm", file]);
}

/// The checkouts of a worker's merge: a checkout `main` whose worktree `.worktrees/issue-1`
/// has one commit of its own, while origin's trunk has moved one commit on from where both
/// started. `other` is another clone of origin, which moves its trunk without `main` knowing.
pub struct MergeFixture {
    pub main: PathBuf,
    pub tree: PathBuf,
    pub origin: PathBuf,
    pub other: PathBuf,
}

pub fn merge_fixture(root: &Path, branch: &str) -> MergeFixture {
    let (main, origin, other) = (
        root.join("main"),
        root.join("origin.git"),
        root.join("other"),
    );
    git(root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    git(root, &["init", "-q", "-b", "main", "main"]);
    git(&main, &["config", "user.name", "t"]);
    git(&main, &["config", "user.email", "t@t"]);
    let url = origin.display().to_string();
    git(&main, &["remote", "add", "origin", &url]);
    write(&main.join(".gitignore"), ".worktrees/\n");
    // A file under .claude/ for worker-merge to leave to the lead: not the settings, which a
    // worker's sandbox refuses to write anywhere.
    write(&main.join(".claude/tracked"), "{}\n");
    write(&main.join("f"), "a\n");
    git(&main, &["add", "-A"]);
    git(&main, &["commit", "-qm", "a"]);
    git(&main, &["push", "-q", "origin", "main"]);
    let dir = ".worktrees/issue-1";
    git(&main, &["worktree", "add", "-q", "-b", branch, dir]);
    let tree = main.join(dir);
    git(root, &["clone", "-q", "origin.git", "other"]);
    commit(&tree, "g", "worker\n");
    git(&tree, &["push", "-q", "origin", branch]);
    commit(&other, "h", "trunk\n");
    git(&other, &["push", "-q", "origin", "main"]);
    MergeFixture {
        main,
        tree,
        origin,
        other,
    }
}
