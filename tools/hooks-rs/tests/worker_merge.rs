mod common;

use common::{
    executable, forge_graph_tree, forge_object, git, git_command, git_stdout, hook, run, write,
    Output, TempDir,
};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

const BRANCH: &str = "feature/issue-1";

/// A checkout `main` whose worktree `.worktrees/issue-1` has one commit of its own, while
/// origin's trunk has moved one commit on from where both started.
struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    tree: PathBuf,
    origin: PathBuf,
    /// Another clone of origin, which moves its trunk without the main checkout knowing.
    other: PathBuf,
}

/// The commit a run made, with the command it printed for the worker.
struct Merged {
    id: String,
    command: String,
}

impl Fixture {
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let (main, origin, other) = (
            root.join("main"),
            root.join("origin.git"),
            root.join("other"),
        );
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&root, &["init", "-q", "-b", "main", "main"]);
        git(&main, &["config", "user.name", "t"]);
        git(&main, &["config", "user.email", "t@t"]);
        let url = origin.display().to_string();
        git(&main, &["remote", "add", "origin", &url]);
        write(&main.join(".gitignore"), ".worktrees/\n");
        write(&main.join(".claude/settings.json"), "{}\n");
        write(&main.join("f"), "a\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "a"]);
        git(&main, &["push", "-q", "origin", "main"]);
        let dir = ".worktrees/issue-1";
        git(&main, &["worktree", "add", "-q", "-b", BRANCH, dir]);
        let tree = main.join(dir);
        git(&root, &["clone", "-q", "origin.git", "other"]);
        let fixture = Fixture {
            tmp,
            main,
            tree,
            origin,
            other,
        };
        fixture.commit_in_tree("g", "worker\n");
        git(&fixture.tree, &["push", "-q", "origin", BRANCH]);
        fixture.move_trunk("h", "trunk\n");
        fixture
    }

    fn commit_in_tree(&self, file: &str, text: &str) {
        commit(&self.tree, file, text);
    }

    /// Commit `file` on origin's trunk and return the new tip.
    fn move_trunk(&self, file: &str, text: &str) -> String {
        commit(&self.other, file, text);
        git(&self.other, &["push", "-q", "origin", "main"]);
        git_stdout(&self.other, &["rev-parse", "HEAD"])
    }

    fn work(&self) -> PathBuf {
        self.tmp
            .path()
            .canonicalize()
            .expect("resolve")
            .join("work")
    }

    fn store(&self) -> PathBuf {
        self.work().join("store.git")
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = hook("worker-merge");
        command
            .args(args)
            .current_dir(dir)
            .env("AGENT_WORK", self.work());
        command
    }

    fn merge_with(&self, args: &[&str]) -> Output {
        run(&mut self.command(&self.main, args), "")
    }

    fn merge(&self) -> Output {
        self.merge_with(&["w-1"])
    }

    /// Run a merge that must succeed.
    fn merged_with(&self, args: &[&str]) -> Merged {
        let out = self.merge_with(args);
        assert_eq!(out.code, 0, "{}", out.text());
        let id = out
            .stdout
            .lines()
            .next()
            .and_then(|line| line.rsplit_once(": "))
            .unwrap_or_else(|| panic!("no commit id in: {}", out.stdout))
            .1
            .to_owned();
        let report = self.report("w-1");
        let command = report.lines().last().expect("a command").to_owned();
        Merged { id, command }
    }

    /// What the last run for `worker` wrote to its log.
    fn report(&self, worker: &str) -> String {
        fs::read_to_string(self.work().join(format!("logs/worker-merge-{worker}.log")))
            .expect("the log")
    }

    fn install_left(&self) -> Output {
        self.merge_with(&["w-1", "--install-left"])
    }

    fn merged(&self) -> Merged {
        self.merged_with(&["w-1"])
    }

    /// Run the printed command in the worktree, as the worker does.
    fn take(&self, merged: &Merged) -> Output {
        self.take_in(&self.tree, merged)
    }

    fn take_in(&self, dir: &Path, merged: &Merged) -> Output {
        let mut command = Command::new("bash");
        command
            .args(["-c", &merged.command])
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        run(&mut command, "")
    }

    fn merge_and_take(&self) -> Merged {
        let merged = self.merged();
        let out = self.take(&merged);
        assert_eq!(out.code, 0, "{}", out.text());
        merged
    }

    /// A read of the lead's store.
    fn in_store(&self, args: &[&str]) -> String {
        git_stdout(&self.store(), args)
    }

    fn head(&self) -> String {
        git_stdout(&self.tree, &["rev-parse", "HEAD"])
    }

    fn tip(&self) -> String {
        git_stdout(&self.origin, &["rev-parse", "main"])
    }

    fn status(&self) -> String {
        git_stdout(&self.tree, &["status", "--porcelain"])
    }

    /// Everything of the worktree and the shared repository a merge could move.
    fn untouched(&self) -> (String, String, String, Vec<u8>) {
        let index = git_stdout(&self.tree, &["rev-parse", "--git-path", "index"]);
        (
            git_stdout(&self.main, &["for-each-ref"]),
            self.head(),
            self.status(),
            fs::read(index).expect("read the index"),
        )
    }

    /// Assert the command refuses for `reason` and prints no commit for the worker.
    fn assert_refused_with(&self, args: &[&str], reason: &str) {
        let out = self.merge_with(args);
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(
            out.stderr.contains(reason),
            "want {reason:?}: {}",
            out.stderr
        );
        assert_eq!(out.stdout, "");
    }

    fn assert_refused(&self, reason: &str) {
        self.assert_refused_with(&["w-1"], reason);
    }

    /// A directory of the state directory holding `files`, as the lead's reviewed copy.
    fn resolved(&self, dir: &str, files: &[(&str, &str)]) -> String {
        let dir = self.work().join(dir);
        fs::create_dir_all(&dir).expect("create the directory");
        for (file, text) in files {
            write(&dir.join(file), text);
        }
        dir.display().to_string()
    }
}

/// Make `file` of the clone `dir` executable in its last commit, and push the trunk.
fn chmod_in(dir: &Path, file: &str) {
    fs::set_permissions(dir.join(file), fs::Permissions::from_mode(0o755)).expect("chmod");
    git(dir, &["add", "-f", file]);
    git(dir, &["commit", "-qm", "mode"]);
    git(dir, &["push", "-q", "origin", "main"]);
}

fn commit(dir: &Path, file: &str, text: &str) {
    write(&dir.join(file), text);
    git(dir, &["add", "-f", file]);
    git(dir, &["commit", "-qm", file]);
}

#[test]
fn merges_in_the_store_and_writes_nothing_in_the_worktree() {
    let fixture = Fixture::new("merge-clean");
    let refs = git_stdout(&fixture.origin, &["for-each-ref"]);
    let before = fixture.untouched();
    let merged = fixture.merged();
    assert_eq!(fixture.untouched(), before);
    assert!(!fixture.tree.join("h").exists());
    let format = "--format=%P|%ce|%(trailers:key=Agent-Session,valueonly,separator=)";
    assert_eq!(
        fixture.in_store(&["log", "-1", format, &merged.id]),
        format!("{} {}|t@t|w-1", fixture.head(), fixture.tip())
    );
    assert_eq!(
        fixture.in_store(&["rev-parse", &format!("refs/lead/{}", merged.id)]),
        merged.id
    );
    assert_eq!(git_stdout(&fixture.origin, &["for-each-ref"]), refs);
}

#[test]
fn shows_the_whole_report_when_its_log_cannot_be_written() {
    let fixture = Fixture::new("merge-log-link");
    let victim = fixture.work().join("victim");
    write(&victim, "keep\n");
    fs::create_dir_all(fixture.work().join("logs")).expect("make the logs directory");
    std::os::unix::fs::symlink(&victim, fixture.work().join("logs/worker-merge-w-1.log"))
        .expect("plant the link");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.contains("merged "), "{}", out.stdout);
    assert!(out.stdout.lines().count() > 1, "{}", out.stdout);
    assert!(out.stderr.contains("worker-merge:"), "{}", out.stderr);
    assert_eq!(fs::read_to_string(&victim).expect("read it"), "keep\n");
}

impl Fixture {
    /// What the permission hook of the session `worker` decides about a Bash call.
    fn permitted(&self, worker: &str, command: &str) -> String {
        self.permitted_with(worker, command, false)
    }

    /// The same, for a call that asks to run outside the sandbox when `unsandboxed`.
    fn permitted_with(&self, worker: &str, command: &str, unsandboxed: bool) -> String {
        let payload = serde_json::json!({
            "cwd": self.tree,
            "tool_name": "Bash",
            "tool_input": {"command": command, "dangerouslyDisableSandbox": unsandboxed},
        });
        let mut hook = hook("worker-permission");
        hook.env("AGENT_WORKER", worker)
            .env("AGENT_WORK", self.work())
            .current_dir(&self.tree);
        let out = run(&mut hook, &payload.to_string());
        let printed: serde_json::Value = serde_json::from_str(&out.stdout).expect("a decision");
        printed["hookSpecificOutput"]["decision"]["behavior"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
}

#[test]
fn the_worker_may_run_only_the_command_printed_for_it() {
    let fixture = Fixture::new("merge-permission");
    let merged = fixture.merged();
    assert!(merged.command.contains(".claude"), "{}", merged.command);
    assert_eq!(fixture.permitted("w-1", &merged.command), "allow");
    assert!(merged.command.starts_with("true && "), "{}", merged.command);
    let stored = std::fs::read_to_string(fixture.work().join("merge-command.w-1")).unwrap();
    assert_eq!(stored, merged.command);
    let changed = merged.command.replacen("--quiet", "--quiet ", 1);
    assert_eq!(fixture.permitted("w-1", &changed), "deny");
    assert_eq!(
        fixture.permitted("w-1", &format!("{}\n", merged.command)),
        "deny"
    );
    assert_eq!(fixture.permitted("w-2", &merged.command), "deny");
    assert_eq!(fixture.permitted_with("w-1", &merged.command, true), "deny");
}

#[test]
fn a_later_run_replaces_the_command_the_worker_may_run() {
    let fixture = Fixture::new("merge-permission-replaced");
    let first = fixture.merged();
    fixture.take(&first);
    fixture.move_trunk("i", "more\n");
    let second = fixture.merged();
    assert_ne!(first.command, second.command);
    assert_eq!(fixture.permitted("w-1", &second.command), "allow");
    assert_eq!(fixture.permitted("w-1", &first.command), "deny");
}

#[test]
fn the_printed_command_takes_the_merge_and_leaves_a_clean_tree() {
    let fixture = Fixture::new("merge-take");
    // A file the trunk deletes must go too.
    commit(&fixture.other, "doomed", "x\n");
    git(&fixture.other, &["push", "-q", "origin", "main"]);
    fixture.merge_and_take();
    git(&fixture.other, &["rm", "-q", "doomed"]);
    git(&fixture.other, &["commit", "-qm", "rm"]);
    git(&fixture.other, &["push", "-q", "origin", "main"]);
    let merged = fixture.merge_and_take();
    assert_eq!(fixture.head(), merged.id);
    assert_eq!(fixture.status(), "");
    assert!(fixture.tree.join("h").exists());
    assert!(!fixture.tree.join("doomed").exists());
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.contains("already holds"), "{}", out.stdout);
}

#[test]
fn the_printed_command_writes_only_the_files_the_commit_changes() {
    let fixture = Fixture::new("merge-take-scoped");
    // A file git is told not to look at, standing for one a sandbox hides from it.
    git(&fixture.tree, &["update-index", "--assume-unchanged", "f"]);
    fs::remove_file(fixture.tree.join("f")).expect("remove the file");
    let merged = fixture.merge_and_take();
    assert_eq!(fixture.head(), merged.id);
    assert!(fixture.tree.join("h").exists());
    assert!(!fixture.tree.join("f").exists());
}

#[test]
fn the_printed_command_neither_widens_a_directory_nor_a_glob() {
    let fixture = Fixture::new("merge-take-narrow");
    fixture.move_trunk("d/kept", "x\n");
    fixture.merge_and_take();
    for file in ["f", "d/kept"] {
        git(&fixture.tree, &["update-index", "--assume-unchanged", file]);
        fs::remove_file(fixture.tree.join(file)).expect("remove the file");
    }
    fixture.move_trunk("d/new", "y\n");
    fixture.move_trunk("[f]", "z\n");
    fixture.merge_and_take();
    assert!(!fixture.tree.join("d/kept").exists());
    assert!(!fixture.tree.join("f").exists());
}

#[test]
fn the_printed_command_runs_below_the_root_of_a_quoted_path() {
    let fixture = Fixture::new("merge-take-it's here");
    let merged = fixture.merged();
    let out = fixture.take_in(&fixture.tree.join(".claude"), &merged);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.status(), "");
}

#[test]
fn the_printed_command_stays_out_of_a_nested_repository() {
    let fixture = Fixture::new("merge-take-nested");
    let marker = fixture.tmp.path().join("ran");
    let nested = fixture.tree.join("nested");
    git(&fixture.tree, &["init", "-q", "nested"]);
    let filter = format!("touch '{}'; cat", marker.display());
    git(&nested, &["config", "filter.planted.clean", &filter]);
    write(&nested.join(".gitattributes"), "x filter=planted\n");
    write(&nested.join("x"), "a\n");
    git(&nested, &["add", "-A"]);
    git(&nested, &["commit", "-qm", "x"]);
    git(&fixture.tree, &["add", "nested"]);
    git(&fixture.tree, &["commit", "-qm", "nested"]);
    // The same size, so only the filter can tell git whether the file changed.
    write(&nested.join("x"), "b\n");
    fs::remove_file(&marker).expect("the filter ran on add");
    fixture.merge_and_take();
    assert!(!marker.exists());
}

#[test]
fn the_printed_command_takes_a_merge_that_changes_no_file() {
    let fixture = Fixture::new("merge-take-same");
    // The branch already holds what the trunk added, so only its history moves.
    fixture.commit_in_tree("h", "trunk\n");
    write(&fixture.tree.join("g"), "edited\n");
    let merged = fixture.merge_and_take();
    assert_eq!(fixture.head(), merged.id);
    assert_eq!(fixture.status(), " M g");
}

#[test]
fn the_printed_command_keeps_the_unstaged_deletion_of_a_file_the_commit_changes() {
    let fixture = Fixture::new("merge-take-deleted");
    fixture.move_trunk("f", "trunk\n");
    let merged = fixture.merged();
    let head = fixture.head();
    fs::remove_file(fixture.tree.join("f")).expect("remove the file");
    assert_ne!(fixture.take(&merged).code, 0);
    assert_eq!(fixture.head(), head);
    assert!(!fixture.tree.join("f").exists());
}

#[test]
fn the_printed_command_keeps_work_it_would_overwrite() {
    // Edited where the trunk edits, staged anywhere, and untracked where the trunk adds.
    for (i, (file, staged)) in [("f", false), ("g", true), ("h", false)]
        .into_iter()
        .enumerate()
    {
        let fixture = Fixture::new(&format!("merge-take-dirty-{i}"));
        fixture.move_trunk("f", "trunk\n");
        let merged = fixture.merged();
        let head = fixture.head();
        write(&fixture.tree.join(file), "edited\n");
        if staged {
            git(&fixture.tree, &["add", file]);
        }
        let before = fixture.status();
        assert_ne!(fixture.take(&merged).code, 0, "case {i}");
        assert_eq!(fixture.head(), head);
        assert_eq!(fixture.status(), before);
    }
}

#[test]
fn the_printed_command_keeps_an_ignored_file_in_its_way() {
    let fixture = Fixture::new("merge-take-ignored");
    let merged = fixture.merged();
    let head = fixture.head();
    write(&fixture.main.join(".git/info/exclude"), "h\n");
    write(&fixture.tree.join("h"), "worker\n");
    assert_ne!(fixture.take(&merged).code, 0);
    assert_eq!(fixture.head(), head);
    let text = fs::read_to_string(fixture.tree.join("h")).expect("the ignored file");
    assert_eq!(text, "worker\n");
}

#[test]
fn the_printed_command_keeps_ignored_files_under_a_directory_that_becomes_a_file() {
    let fixture = Fixture::new("merge-take-ignored-dir");
    fixture.move_trunk("d/x", "x\n");
    fixture.merge_and_take();
    git(&fixture.other, &["rm", "-q", "d/x"]);
    fixture.move_trunk("d", "now a file\n");
    let merged = fixture.merged();
    let head = fixture.head();
    write(&fixture.main.join(".git/info/exclude"), "d/ignored\n");
    write(&fixture.tree.join("d/ignored"), "worker\n");
    assert_ne!(fixture.take(&merged).code, 0);
    assert_eq!(fixture.head(), head);
    let text = fs::read_to_string(fixture.tree.join("d/ignored")).expect("the ignored file");
    assert_eq!(text, "worker\n");
}

#[test]
fn the_printed_command_keeps_an_ignored_file_added_to_an_existing_directory() {
    let fixture = Fixture::new("merge-take-ignored-nested");
    fixture.move_trunk("d/x", "x\n");
    fixture.merge_and_take();
    fixture.move_trunk("d/y", "y\n");
    let merged = fixture.merged();
    let head = fixture.head();
    write(&fixture.main.join(".git/info/exclude"), "d/y\n");
    write(&fixture.tree.join("d/y"), "worker\n");
    assert_ne!(fixture.take(&merged).code, 0);
    assert_eq!(fixture.head(), head);
    let text = fs::read_to_string(fixture.tree.join("d/y")).expect("the ignored file");
    assert_eq!(text, "worker\n");
}

#[test]
fn the_printed_command_reads_an_added_name_as_no_glob() {
    let fixture = Fixture::new("merge-take-glob-added");
    fixture.move_trunk("i*", "trunk\n");
    write(&fixture.main.join(".git/info/exclude"), "ix\n");
    write(&fixture.tree.join("ix"), "worker\n");
    fixture.merge_and_take();
    let text = fs::read_to_string(fixture.tree.join("ix")).expect("the ignored file");
    assert_eq!(text, "worker\n");
}

/// A fixture whose worktree has cloned the submodule `sub`, the repository it came from, and the
/// means to move its gitlink on the trunk to that repository's head.
fn with_submodule(test: &str) -> (Fixture, PathBuf, impl Fn(&Fixture)) {
    let fixture = Fixture::new(test);
    let lib = fixture.tmp.path().join("lib");
    git(fixture.tmp.path(), &["init", "-q", "lib"]);
    commit(&lib, "x", "one\n");
    let source = lib.clone();
    let gitlink = move |fixture: &Fixture| {
        let id = git_stdout(&source, &["rev-parse", "HEAD"]);
        let entry = format!("160000,{id},sub");
        git(
            &fixture.other,
            &["update-index", "--add", "--cacheinfo", &entry],
        );
    };
    gitlink(&fixture);
    let modules = "[submodule \"sub\"]\n\tpath = sub\n\turl = ../lib\n";
    fixture.move_trunk(".gitmodules", modules);
    fixture.merge_and_take();
    git(
        &fixture.tree,
        &["clone", "-q", &lib.display().to_string(), "sub"],
    );
    git(&fixture.main, &["config", "submodule.sub.url", "../lib"]);
    (fixture, lib, gitlink)
}

#[test]
fn the_printed_command_fetches_nothing_in_a_submodule() {
    let (fixture, lib, gitlink) = with_submodule("merge-take-submodule");
    let marker = fixture.tmp.path().join("ran");
    let planted = format!("touch '{}'; git-upload-pack", marker.display());
    let nested = fixture.tree.join("sub");
    git(&nested, &["config", "remote.origin.uploadpack", &planted]);
    commit(&lib, "x", "two\n");
    gitlink(&fixture);
    fixture.move_trunk("h2", "h2\n");
    fixture.merge_and_take();
    assert!(!marker.exists());
}

#[test]
fn the_printed_command_moves_no_submodule_where_the_config_asks_for_it() {
    let (fixture, lib, gitlink) = with_submodule("merge-take-recurse");
    let nested = fixture.tree.join("sub");
    let before = git_stdout(&nested, &["rev-parse", "HEAD"]);
    git(&fixture.main, &["config", "submodule.recurse", "true"]);
    commit(&lib, "x", "two\n");
    // The submodule holds the commit already, so a recursing step could check it out.
    git(&nested, &["fetch", "-q"]);
    gitlink(&fixture);
    fixture.move_trunk("h2", "h2\n");
    // A step that enters the submodule runs what its config names.
    let marker = fixture.tmp.path().join("ran");
    let planted = format!("touch '{}'; false", marker.display());
    git(&nested, &["config", "core.fsmonitor", &planted]);
    let merged = fixture.merge_and_take();
    assert!(!marker.exists());
    git(&nested, &["config", "--unset", "core.fsmonitor"]);
    assert_eq!(fixture.head(), merged.id);
    assert_eq!(git_stdout(&nested, &["rev-parse", "HEAD"]), before);
}

/// A runner that is root reads through the mode, and this then proves nothing: CI's are not.
/// Sets a path's mode and puts another back when dropped, so that a panic in between still
/// leaves a fixture whose temp directory can be removed.
struct Hidden(PathBuf, u32);

impl Hidden {
    fn new(path: &Path, hidden: u32, shown: u32) -> Hidden {
        fs::set_permissions(path, fs::Permissions::from_mode(hidden)).expect("chmod");
        Hidden(path.to_path_buf(), shown)
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(self.1));
    }
}

/// Take a merge that changes `file` while `hide`, a path in the worktree, has the mode `hidden`:
/// the command must fail and leave `HEAD` where it was. Returns what it printed.
fn take_while_hidden(test: &str, file: &str, hide: &str, hidden: u32, shown: u32) -> Output {
    let fixture = Fixture::new(test);
    fixture.move_trunk(file, "one\n");
    fixture.merge_and_take();
    fixture.move_trunk(file, "two\n");
    let merged = fixture.merged();
    let head = fixture.head();
    let out = {
        let _hidden = Hidden::new(&fixture.tree.join(hide), hidden, shown);
        fixture.take(&merged)
    };
    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), head);
    out
}

#[test]
fn the_printed_command_stops_before_a_changed_file_the_worker_cannot_read() {
    take_while_hidden("merge-take-hidden", "hidden/x", "hidden", 0o000, 0o755);
}

/// Skipped as root, which reads through every mode.
#[test]
fn the_printed_command_names_a_changed_file_the_worker_cannot_open() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let out = take_while_hidden("merge-take-unopenable", "x", "x", 0o000, 0o644);
    assert!(out.text().contains("x: "), "{}", out.text());
}

/// Take, with its directory unreadable, a merge that adds, changes or deletes a hidden name.
fn takes_a_hidden_name(test: &str, path: &str, before: Option<&str>, after: Option<&str>) {
    let fixture = Fixture::new(test);
    if let Some(text) = before {
        fixture.move_trunk(path, text);
        fixture.merge_and_take();
    }
    match after {
        Some(text) => {
            fixture.move_trunk(path, text);
        }
        None => {
            git(&fixture.other, &["rm", "-q", path]);
            git(&fixture.other, &["commit", "-qm", "rm"]);
            git(&fixture.other, &["push", "-q", "origin", "main"]);
        }
    }
    let merged = fixture.merged();
    let dir = fixture
        .tree
        .join(Path::new(path).parent().expect("a folder"));
    let mode = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).expect("chmod");
    if dir.exists() {
        mode(0o000);
    }
    let out = fixture.take(&merged);
    if dir.exists() {
        mode(0o755);
    }
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), merged.id);
    git(&fixture.tree, &["diff", "--quiet", "--cached", &merged.id]);
    assert!(
        merged.command.contains("--source=HEAD --staged --pathspec"),
        "{}",
        merged.command
    );
}

/// A runner that is root reads through the mode, and this then proves nothing: CI's are not.
#[test]
fn the_printed_command_takes_a_hidden_name_added_changed_or_deleted() {
    for (case, path) in [("", "credentials/key"), ("-case", "Credentials/key")] {
        let name = |kind: &str| format!("merge-hidden-{kind}{case}");
        takes_a_hidden_name(&name("add"), path, None, Some("one\n"));
        takes_a_hidden_name(&name("change"), path, Some("one\n"), Some("two\n"));
        takes_a_hidden_name(&name("delete"), path, Some("one\n"), None);
    }
}

/// Take, with its folder unreadable, a merge that adds, changes or deletes a name the project's
/// own denies lack: the take names it and moves nothing.
fn stops_on_an_unlisted_hidden_name(test: &str, before: Option<&str>, after: Option<&str>) {
    let path = "private/key";
    let fixture = Fixture::new(test);
    if let Some(text) = before {
        fixture.move_trunk(path, text);
        fixture.merge_and_take();
    }
    match after {
        Some(text) => {
            fixture.move_trunk(path, text);
        }
        None => {
            git(&fixture.other, &["rm", "-q", path]);
            git(&fixture.other, &["commit", "-qm", "rm"]);
            git(&fixture.other, &["push", "-q", "origin", "main"]);
        }
    }
    let merged = fixture.merged();
    let head = fixture.head();
    let dir = fixture.tree.join("private");
    fs::create_dir_all(&dir).expect("a folder");
    let mode = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).expect("chmod");
    mode(0o000);
    let out = fixture.take(&merged);
    mode(0o755);
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(out.text().contains("private/key:"), "{}", out.text());
    assert_eq!(fixture.head(), head);
}

/// A runner that is root reads through the mode, and this then proves nothing: CI's are not.
#[test]
fn the_printed_command_names_a_name_hidden_by_a_deny_it_does_not_know() {
    stops_on_an_unlisted_hidden_name("merge-unlisted-add", None, Some("one\n"));
    stops_on_an_unlisted_hidden_name("merge-unlisted-change", Some("one\n"), Some("two\n"));
    stops_on_an_unlisted_hidden_name("merge-unlisted-delete", Some("one\n"), None);
}

#[test]
fn names_a_hidden_name_for_the_lead_to_install() {
    let fixture = Fixture::new("merge-hidden-names");
    let hidden = [
        ".env.example",
        ".ENV.local",
        "secrets.env.bak",
        "secrets.prod.env",
        "deep/credentials.json",
        "credentials/x",
        "Sub/Credentials.json",
    ];
    let shown = [
        "frontend/.env.example",
        "secrets.txt",
        "env",
        "plain.txt",
        "a/.envs/x",
        "notcredentials.txt",
        "xenv.txt",
        "secretsXenv.bak",
        "secrets.prodXenv",
        "secrets.prod.env.bak",
    ];
    for path in hidden.iter().chain(&shown) {
        fixture.move_trunk(path, "k\n");
    }
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    let line = out
        .stdout
        .lines()
        .find(|line| line.contains("read them:"))
        .expect("the report names them");
    let listed: Vec<&str> = line
        .split("read them: ")
        .nth(1)
        .unwrap()
        .split(' ')
        .collect();
    let mut want = hidden.to_vec();
    want.sort_unstable();
    let mut got = listed.clone();
    got.sort_unstable();
    assert_eq!(got, want, "{}", out.stdout);
    // The command takes it all, and writes the plain files only.
    let merged = fixture.merged();
    let out = fixture.take(&merged);
    assert_eq!(out.code, 0, "{}", out.text());
    for path in shown {
        assert!(fixture.tree.join(path).is_file(), "{path}");
    }
    assert!(!fixture.tree.join("credentials/x").exists());
}

#[test]
fn the_printed_command_stops_on_an_untracked_file_in_the_way_of_a_hidden_name() {
    let fixture = Fixture::new("merge-hidden-untracked");
    fixture.move_trunk(".env.example", "k\n");
    let merged = fixture.merged();
    let head = fixture.head();
    write(&fixture.tree.join(".env.example"), "mine\n");
    let out = fixture.take(&merged);
    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), head);
}

// The script the printed command runs on each untracked path, as `$1` under the worktree `$0`.
fn probe_script(command: &str, start: &str) -> String {
    command
        .split("sh -c '")
        .skip(1)
        .filter_map(|rest| rest.split('\'').next())
        .find(|script| script.starts_with(start))
        .expect("the script")
        .to_string()
}

fn stub_script(command: &str) -> String {
    probe_script(command, "[ -c ")
}

fn stub_prints(script: &str, dir: &str, name: &str) -> String {
    let out = Command::new("sh")
        .args(["-c", script, dir, name])
        .output()
        .expect("run the script");
    String::from_utf8(out.stdout).expect("utf-8")
}

#[test]
fn the_stub_script_passes_over_a_device_and_prints_a_link_or_a_file() {
    let fixture = Fixture::new("merge-stub-script");
    fixture.move_trunk(".env.test", "k\n");
    let script = stub_script(&fixture.merged().command);
    // /dev/null, a character device and no link, is what a Linux sandbox binds over a path.
    assert_eq!(stub_prints(&script, "/dev", "null"), "");
    let dir = fixture.tree.display().to_string();
    symlink("/dev/null", fixture.tree.join("link")).expect("link");
    write(&fixture.tree.join("plain"), "x\n");
    assert_eq!(stub_prints(&script, &dir, "link"), "link\n");
    assert_eq!(stub_prints(&script, &dir, "plain"), "plain\n");
}

/// Skipped as root, which reads through every mode.
#[test]
fn the_probes_name_a_device_or_an_unreadable_path_and_pass_a_link_or_a_file() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let fixture = Fixture::new("merge-probes");
    fixture.move_trunk(".env.test", "k\n");
    let command = fixture.merged().command;
    let changed = probe_script(&command, "[ -L ");
    let added = probe_script(&command, "if [ -c ");
    let dir = fixture.tree.display().to_string();
    write(&fixture.tree.join("plain"), "x\n");
    symlink("/nonexistent", fixture.tree.join("dangling")).expect("link");
    for script in [&changed, &added] {
        assert!(stub_prints(script, "/dev", "null").starts_with("null: "));
        assert_eq!(stub_prints(script, &dir, "plain"), "");
        assert_eq!(stub_prints(script, &dir, "dangling"), "");
    }
    assert!(stub_prints(&changed, &dir, "gone").starts_with("gone: "));
    // A file the worker cannot open, in a folder it can read: the open must fail and name it.
    write(&fixture.tree.join("secret"), "x\n");
    let secret = {
        let _hidden = Hidden::new(&fixture.tree.join("secret"), 0o000, 0o644);
        stub_prints(&changed, &dir, "secret")
    };
    assert!(secret.starts_with("secret: "), "{secret}");
    // A folder above an added path that cannot be listed or cannot be entered, at any depth.
    fs::create_dir_all(fixture.tree.join("private/sub")).expect("folders");
    let mut printed = Vec::new();
    for (mode, path) in [
        (0o444, "private/key"),
        (0o111, "private/key"),
        (0o000, "private/sub/key"),
    ] {
        let _hidden = Hidden::new(&fixture.tree.join("private"), mode, 0o755);
        printed.push((mode, path, stub_prints(&added, &dir, path)));
    }
    for (mode, path, out) in printed {
        assert!(out.starts_with(path), "{mode:o} {path}");
    }
}

#[test]
fn refuses_an_untracked_file_in_the_way_of_an_added_hidden_path() {
    let fixture = Fixture::new("merge-hidden-in-the-way");
    fixture.move_trunk(".env.test", "k\n");
    write(&fixture.tree.join(".env.test"), "mine\n");
    fixture.assert_refused("in the way of .env.test, a path the worker's sandbox leaves to you");
}

#[test]
fn refuses_an_untracked_file_in_a_folder_an_added_hidden_path_needs() {
    let fixture = Fixture::new("merge-hidden-folder-in-the-way");
    fixture.move_trunk("config/credentials/x", "k\n");
    write(&fixture.tree.join("config/credentials/y"), "mine\n");
    fixture.assert_refused(
        "config/credentials is in the worktree and not in the branch, in the way of \
         config/credentials/x, a path the worker's sandbox leaves to you",
    );
}

#[test]
fn refuses_an_untracked_file_in_the_way_of_an_added_claude_path() {
    let fixture = Fixture::new("merge-claude-in-the-way");
    fixture.move_trunk(".claude/new", "k\n");
    write(&fixture.tree.join(".claude/new"), "mine\n");
    fixture.assert_refused("in the way of .claude/new, a path the worker's sandbox leaves to you");
}

#[test]
fn takes_an_added_hidden_path_over_an_empty_file_a_sandbox_left() {
    let fixture = Fixture::new("merge-hidden-over-empty-file");
    fixture.move_trunk(".env.test", "k\n");
    write(&fixture.tree.join(".env.test"), "");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn refuses_an_untracked_file_in_the_way_of_a_visible_added_path() {
    let fixture = Fixture::new("merge-visible-in-the-way-lead-side");
    fixture.move_trunk("notes.txt", "k\n");
    write(&fixture.tree.join("notes.txt"), "mine\n");
    fixture.assert_refused("in the way of notes.txt: move it away");
}

#[test]
fn refuses_an_empty_untracked_file_in_the_way_of_a_visible_added_path() {
    let fixture = Fixture::new("merge-visible-empty-in-the-way");
    fixture.move_trunk("notes.txt", "k\n");
    write(&fixture.tree.join("notes.txt"), "");
    fixture.assert_refused("in the way of notes.txt: move it away");
}

#[test]
fn takes_a_visible_added_path_beside_an_untracked_file_in_its_folder() {
    let fixture = Fixture::new("merge-visible-beside-untracked");
    fixture.move_trunk("docs2/a.txt", "k\n");
    write(&fixture.tree.join("docs2/y"), "mine\n");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn refuses_a_hidden_folder_whose_tracked_neighbour_only_shares_its_prefix() {
    let fixture = Fixture::new("merge-hidden-prefix-neighbour");
    fixture.commit_in_tree(".env.d2/z", "z\n");
    fixture.move_trunk(".env.d/x", "k\n");
    write(&fixture.tree.join(".env.d/y"), "mine\n");
    fixture.assert_refused(
        ".env.d is in the worktree and not in the branch, in the way of .env.d/x, a path the \
         worker's sandbox leaves to you",
    );
}

#[test]
fn takes_a_hidden_path_into_a_tracked_folder_whose_tracked_name_has_upper_case() {
    let fixture = Fixture::new("merge-hidden-tracked-upper");
    fixture.commit_in_tree("Credentials/a", "a\n");
    fixture.move_trunk("credentials/b", "b\n");
    write(&fixture.tree.join("credentials/y"), "mine\n");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn takes_an_added_hidden_path_into_a_tracked_folder() {
    let fixture = Fixture::new("merge-hidden-into-tracked-folder");
    fixture.commit_in_tree("credentials/a", "a\n");
    fixture.move_trunk("credentials/b", "b\n");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn takes_an_added_hidden_path_into_a_tracked_folder_whatever_its_case() {
    let fixture = Fixture::new("merge-hidden-into-tracked-folder-case");
    fixture.commit_in_tree("credentials/a", "a\n");
    fixture.move_trunk("Credentials/b", "b\n");
    write(&fixture.tree.join("Credentials/y"), "mine\n");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn the_printed_command_stops_on_an_untracked_file_in_the_way_of_a_visible_added_path() {
    let fixture = Fixture::new("merge-visible-in-the-way");
    fixture.move_trunk("notes.txt", "k\n");
    let merged = fixture.merged();
    write(&fixture.tree.join("notes.txt"), "mine\n");
    let head = fixture.head();
    assert_ne!(fixture.take(&merged).code, 0);
    assert_eq!(fixture.head(), head);
}

#[test]
fn the_printed_command_stops_on_a_visible_added_path_even_if_its_blocker_looks_like_a_stub() {
    let fixture = Fixture::new("merge-visible-stub-blocker");
    fixture.move_trunk("notes.txt", "k\n");
    let merged = fixture.merged();
    let script = stub_script(&merged.command);
    let skipping = Merged {
        id: merged.id.clone(),
        command: merged.command.replace(&script, "exit 0"),
    };
    write(&fixture.tree.join("notes.txt"), "mine\n");
    let head = fixture.head();
    assert_ne!(fixture.take(&skipping).code, 0);
    assert_eq!(fixture.head(), head);
}

#[test]
fn the_printed_command_stops_on_a_moved_head() {
    let fixture = Fixture::new("merge-take-moved");
    let merged = fixture.merged();
    // An empty commit: only the compare of `HEAD` can tell the branch moved.
    let empty = ["commit", "-q", "--allow-empty", "-m", "later"];
    git(&fixture.tree, &empty);
    let head = fixture.head();
    assert_ne!(fixture.take(&merged).code, 0);
    assert_eq!(fixture.head(), head);
}

/// A runner that is root writes through the mode, and this then proves nothing: CI's are not.
#[test]
fn a_file_the_worker_cannot_write_stays_modified_and_unstaged() {
    let fixture = Fixture::new("merge-take-protected");
    fixture.move_trunk("ro/x", "one\n");
    fixture.merge_and_take();
    fixture.move_trunk("ro/x", "two\n");
    fixture.move_trunk("h", "again\n");
    let merged = fixture.merged();
    let dir = fixture.tree.join("ro");
    let mode = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).expect("chmod");
    mode(0o555);
    let out = fixture.take(&merged);
    mode(0o755);
    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), merged.id);
    assert_eq!(fixture.status(), " M ro/x");
    let text = fs::read_to_string(fixture.tree.join("h")).expect("the other file");
    assert_eq!(text, "again\n");
}

#[test]
fn the_printed_command_takes_a_merge_beside_work_it_leaves_alone() {
    let fixture = Fixture::new("merge-take-beside");
    fixture.merge_and_take();
    // The trunk only edits: no path is added for the untracked check to look for.
    fixture.move_trunk("h", "again\n");
    write(&fixture.tree.join("stray"), "worker\n");
    write(&fixture.tree.join("g"), "edited\n");
    // A pipe where a tracked file was stands for a file a Linux sandbox hides.
    fs::remove_file(fixture.tree.join("f")).expect("remove the file");
    let made = Command::new("mkfifo").arg(fixture.tree.join("f")).status();
    assert!(made.expect("run mkfifo").success());
    let merged = fixture.merge_and_take();
    assert_eq!(fixture.head(), merged.id);
    let text = fs::read_to_string(fixture.tree.join("h")).expect("the changed file");
    assert_eq!(text, "again\n");
    let text = fs::read_to_string(fixture.tree.join("g")).expect("the edited file");
    assert_eq!(text, "edited\n");
    assert!(fixture.tree.join("stray").exists());
}

#[test]
fn the_printed_command_stops_on_a_link_git_would_write_through() {
    // A symlink and a hard link in the directories git writes under; and no reflog at all.
    let cases = [
        ("worktrees/issue-1/planted", Some(true)),
        ("logs/planted", Some(true)),
        ("worktrees/issue-1/planted", Some(false)),
        ("logs/refs/planted", Some(false)),
        // git takes a name that starts with a dot for no ref, so only the command sees these.
        ("refs/heads/.planted", Some(true)),
        ("refs/.planted", Some(false)),
        ("logs", None),
    ];
    for (i, (path, link)) in cases.into_iter().enumerate() {
        let fixture = Fixture::new(&format!("merge-take-link-{i}"));
        let merged = fixture.merged();
        let head = fixture.head();
        let path = fixture.main.join(".git").join(path);
        let target = fixture.tmp.path().join("target");
        write(&target, "kept\n");
        match link {
            Some(true) => symlink(&target, &path).expect("plant the symlink"),
            Some(false) => fs::hard_link(&target, &path).expect("plant the hard link"),
            None => fs::remove_dir_all(&path).expect("remove the reflogs"),
        }
        assert_ne!(fixture.take(&merged).code, 0, "case {i}");
        assert_eq!(fixture.head(), head, "case {i}");
    }
}

#[test]
fn the_printed_command_writes_no_fetch_head() {
    let fixture = Fixture::new("merge-take-fetch-head");
    let admin = fixture.main.join(".git/worktrees/issue-1");
    fixture.merge_and_take();
    assert!(!admin.join("FETCH_HEAD").exists());
}

#[test]
fn the_printed_command_keeps_an_ignored_file_where_it_needs_a_directory() {
    // A file, a link to a directory, a link to nothing, and a file one level down.
    for (i, (added, blocked, link)) in [
        ("out/x", "out", None),
        ("out/x", "out", Some(".")),
        ("out/x", "out", Some("nowhere")),
        ("a/b/c", "a/b", None),
    ]
    .into_iter()
    .enumerate()
    {
        let fixture = Fixture::new(&format!("merge-take-parent-{i}"));
        fixture.move_trunk(added, "trunk\n");
        let merged = fixture.merged();
        let head = fixture.head();
        write(
            &fixture.main.join(".git/info/exclude"),
            &format!("{blocked}\n"),
        );
        let path = fixture.tree.join(blocked);
        fs::create_dir_all(path.parent().expect("a parent")).expect("create the parent");
        match link {
            Some(target) => symlink(target, &path).expect("plant the link"),
            None => write(&path, "worker\n"),
        }
        assert_ne!(fixture.take(&merged).code, 0, "case {i}");
        assert_eq!(fixture.head(), head, "case {i}");
        let kind = fs::symlink_metadata(&path).expect("the ignored file");
        assert_eq!(kind.is_symlink(), link.is_some(), "case {i}");
        assert!(!kind.is_dir(), "case {i}");
    }
}

#[test]
fn the_printed_command_keeps_a_file_of_an_untracked_nested_repository() {
    let fixture = Fixture::new("merge-take-clone");
    fixture.move_trunk("a/b/x", "trunk\n");
    let merged = fixture.merged();
    let head = fixture.head();
    write(&fixture.main.join(".git/info/exclude"), "a\n");
    git(&fixture.tree, &["init", "-q", "a"]);
    write(&fixture.tree.join("a/b/x"), "worker\n");
    assert_ne!(fixture.take(&merged).code, 0);
    assert_eq!(fixture.head(), head);
    let text = fs::read_to_string(fixture.tree.join("a/b/x")).expect("the ignored file");
    assert_eq!(text, "worker\n");
}

#[test]
fn the_printed_command_turns_a_tracked_file_into_a_directory() {
    let fixture = Fixture::new("merge-take-file-to-dir");
    git(&fixture.other, &["rm", "-q", "f"]);
    fixture.move_trunk("f/x", "x\n");
    fixture.merge_and_take();
    assert!(fixture.tree.join("f/x").is_file());
    assert_eq!(fixture.status(), "");
}

#[test]
fn refuses_a_file_that_becomes_a_folder_holding_a_hidden_path() {
    let fixture = Fixture::new("merge-file-to-hidden-dir");
    git(&fixture.other, &["rm", "-q", "f"]);
    fixture.move_trunk("f/credentials.json", "k\n");
    let head = fixture.head();
    fixture.assert_refused("turns f into a folder that holds f/credentials.json");
    assert_eq!(fixture.head(), head);
}

#[test]
fn the_printed_command_writes_nothing_under_claude_but_the_index() {
    let fixture = Fixture::new("merge-take-harness");
    fixture.move_trunk(".claude/doomed", "x\n");
    fixture.merge_and_take();
    git(&fixture.tree, &["checkout", "-q", "HEAD", "--", "."]);
    let status = fixture.status();
    assert_eq!(status, "");
    git(&fixture.other, &["rm", "-q", ".claude/doomed"]);
    fixture.move_trunk(".claude/settings.json", "{\"a\": 1}\n");
    // Recorded straight in the index: a file system that folds case would merge the two names.
    let blob = git_stdout(&fixture.other, &["rev-parse", "HEAD:.claude/settings.json"]);
    let entry = format!("100644,{blob},.CLAUDE/upper");
    git(
        &fixture.other,
        &["update-index", "--add", "--cacheinfo", &entry],
    );
    fixture.move_trunk(".claude/new", "y\n");
    // A file outside, so both restores run, here from below the root.
    fixture.move_trunk("h", "again\n");
    let merged = fixture.merged();
    let out = fixture.take_in(&fixture.tree.join(".claude"), &merged);
    assert_eq!(out.code, 0, "{}", out.text());
    let text = fs::read_to_string(fixture.tree.join("h")).expect("the other file");
    assert_eq!(text, "again\n");
    assert_eq!(fixture.head(), merged.id);
    git(&fixture.tree, &["diff", "--quiet", "--cached", &merged.id]);
    let settings = fixture.tree.join(".claude/settings.json");
    let text = fs::read_to_string(settings).expect("the settings");
    assert_eq!(text, "{}\n");
    assert!(fixture.tree.join(".claude/doomed").exists());
    assert!(!fixture.tree.join(".claude/new").exists());
    assert!(!fixture.tree.join(".claude/upper").exists());
    // Where names keep their case, only git can say that `.CLAUDE/upper` was not written.
    let status = fixture.status();
    assert!(status.contains("D .CLAUDE/upper"), "{status}");
}

#[test]
fn names_the_files_under_claude_for_the_lead_to_install() {
    let fixture = Fixture::new("merge-harness-names");
    fixture.move_trunk(".claude/new", "y\n");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    let report = fixture.report("w-1");
    assert!(report.contains("read them: .claude/new\n"), "{report}");
    // The screen holds the verdict, the files to install and the log's path, not the command.
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{}", out.stdout);
    assert!(lines[0].starts_with("merged "), "{}", out.stdout);
    assert!(lines[1].ends_with(": .claude/new"), "{}", out.stdout);
    assert!(lines[2].starts_with("log: "), "{}", out.stdout);
    assert!(
        !out.stdout.contains("The worker takes it"),
        "{}",
        out.stdout
    );
}

#[test]
fn installs_the_files_the_merge_left_and_reports_each() {
    let fixture = Fixture::new("merge-install-left");
    fixture.move_trunk(".claude/gone", "x\n");
    fixture.merge_and_take();
    git(&fixture.tree, &["checkout", "-q", "HEAD", "--", "."]);
    git(&fixture.other, &["rm", "-q", ".claude/gone"]);
    fixture.move_trunk(".claude/tool.sh", "#!/bin/sh\n");
    fixture.move_trunk(".claude/sub/new", "y\n");
    fixture.move_trunk(".claude/settings.json", "{\"a\": 1}\n");
    chmod_in(&fixture.other, ".claude/tool.sh");
    let merged = fixture.merged();
    let out = fixture.take(&merged);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(fixture.tree.join(".claude/gone").exists());
    let first = fixture.install_left();
    assert_eq!(first.code, 0, "{}", first.text());
    for line in [
        "gone .claude/gone",
        "installed .claude/settings.json",
        "installed .claude/sub/new",
        "installed .claude/tool.sh",
    ] {
        assert!(first.stdout.contains(line), "{line}: {}", first.stdout);
    }
    let tree = &fixture.tree;
    assert!(!tree.join(".claude/gone").exists());
    assert_eq!(
        fs::read_to_string(tree.join(".claude/sub/new")).unwrap(),
        "y\n"
    );
    let mode = fs::metadata(tree.join(".claude/tool.sh"))
        .unwrap()
        .permissions();
    assert_eq!(mode.mode() & 0o111, 0o111);
    assert_eq!(fixture.status(), "");
    // A second run installs the same bytes and changes nothing.
    let second = fixture.install_left();
    assert_eq!(second.code, 0, "{}", second.text());
    assert_eq!(second.stdout, first.stdout);
    assert_eq!(fixture.status(), "");
}

#[test]
fn an_install_refuses_a_link_on_the_path_and_writes_nothing() {
    let fixture = Fixture::new("merge-install-link");
    fixture.move_trunk(".claude/a", "a\n");
    fixture.move_trunk(".claude/dir/b", "b\n");
    let merged = fixture.merged();
    assert_eq!(fixture.take(&merged).code, 0);
    let outside = fixture.tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    symlink(&outside, fixture.tree.join(".claude/dir")).unwrap();
    let out = fixture.install_left();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("is a link"), "{}", out.stderr);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert!(!fixture.tree.join(".claude/a").exists());
}

#[test]
fn an_install_refuses_a_link_entry_in_the_merge_commit() {
    let fixture = Fixture::new("merge-install-entry");
    fixture.move_trunk(".claude/a", "a\n");
    symlink("/etc/passwd", fixture.other.join(".claude/l")).unwrap();
    git(&fixture.other, &["add", "-f", ".claude/l"]);
    git(&fixture.other, &["commit", "-qm", "link"]);
    git(&fixture.other, &["push", "-q", "origin", "main"]);
    let merged = fixture.merged();
    assert_eq!(fixture.take(&merged).code, 0);
    let out = fixture.install_left();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("is a link"), "{}", out.stderr);
    assert!(!fixture.tree.join(".claude/a").exists());
}

#[test]
fn a_run_that_merges_nothing_drops_the_earlier_record() {
    let fixture = Fixture::new("merge-install-stale");
    fixture.move_trunk(".claude/a", "a\n");
    let merged = fixture.merged();
    assert_eq!(fixture.take(&merged).code, 0);
    // The branch now holds the trunk: this run merges nothing.
    assert_eq!(fixture.merge().code, 0);
    let out = fixture.install_left();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("merge-left.w-1"), "{}", out.stderr);
    assert!(!fixture.tree.join(".claude/a").exists());
}

#[test]
fn an_install_refuses_a_link_on_a_leading_folder_of_the_merge_commit() {
    let fixture = Fixture::new("merge-install-parent-link");
    let before = fixture.head();
    fs::create_dir_all(fixture.other.join(".claude")).unwrap();
    symlink("/etc", fixture.other.join(".claude/d")).unwrap();
    git(&fixture.other, &["add", "-f", ".claude/d"]);
    git(&fixture.other, &["commit", "-qm", "link"]);
    git(&fixture.other, &["push", "-q", "origin", "main"]);
    let merged = fixture.merged();
    assert_eq!(fixture.take(&merged).code, 0);
    // A record that names a path below the link, as no merge's own would.
    let record = format!("{} {before}\n.claude/d/b\n", merged.id);
    write(&fixture.work().join("merge-left.w-1"), &record);
    let out = fixture.install_left();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("is a link"), "{}", out.stderr);
}

#[test]
fn an_install_refuses_before_the_worker_takes_the_merge() {
    let fixture = Fixture::new("merge-install-early");
    fixture.move_trunk(".claude/a", "a\n");
    fixture.merged();
    let out = fixture.install_left();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("not the merge"), "{}", out.stderr);
    assert!(!fixture.tree.join(".claude/a").exists());
}

#[test]
fn an_install_keeps_a_file_that_is_not_the_branch_s_own_version() {
    let fixture = Fixture::new("merge-install-tampered");
    fixture.move_trunk(".claude/a", "a\n");
    let merged = fixture.merged();
    assert_eq!(fixture.take(&merged).code, 0);
    write(&fixture.tree.join(".claude/a"), "tampered\n");
    let out = fixture.install_left();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("neither"), "{}", out.stderr);
    let text = fs::read_to_string(fixture.tree.join(".claude/a")).unwrap();
    assert_eq!(text, "tampered\n");
}

#[test]
fn an_install_guards_every_path_before_it_writes_the_first() {
    let fixture = Fixture::new("merge-install-order");
    fixture.move_trunk(".claude/a", "a\n");
    fixture.move_trunk(".claude/b", "b\n");
    let merged = fixture.merged();
    assert_eq!(fixture.take(&merged).code, 0);
    // The second path is the one that is guarded: the first must stay unwritten.
    write(&fixture.tree.join(".claude/b"), "tampered\n");
    let out = fixture.install_left();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains(".claude/b"), "{}", out.stderr);
    assert!(!fixture.tree.join(".claude/a").exists());
    let text = fs::read_to_string(fixture.tree.join(".claude/b")).unwrap();
    assert_eq!(text, "tampered\n");
}

#[test]
fn an_install_clears_an_execute_bit_the_tree_dropped() {
    let fixture = Fixture::new("merge-install-mode");
    fixture.move_trunk(".claude/tool.sh", "#!/bin/sh\n");
    chmod_in(&fixture.other, ".claude/tool.sh");
    let first = fixture.merged();
    assert_eq!(fixture.take(&first).code, 0);
    assert_eq!(fixture.install_left().code, 0);
    git(&fixture.tree, &["checkout", "-q", "HEAD", "--", "."]);
    fs::set_permissions(
        fixture.other.join(".claude/tool.sh"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    git(&fixture.other, &["add", "-f", ".claude/tool.sh"]);
    git(&fixture.other, &["commit", "-qm", "plain"]);
    git(&fixture.other, &["push", "-q", "origin", "main"]);
    let second = fixture.merged();
    assert_eq!(fixture.take(&second).code, 0);
    let out = fixture.install_left();
    assert_eq!(out.code, 0, "{}", out.text());
    let mode = fs::metadata(fixture.tree.join(".claude/tool.sh")).unwrap();
    assert_eq!(mode.permissions().mode() & 0o111, 0);
}

#[test]
fn an_install_needs_the_record_of_a_merge() {
    let fixture = Fixture::new("merge-install-none");
    let out = fixture.install_left();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("merge-left.w-1"), "{}", out.stderr);
}

#[test]
fn refuses_a_path_the_command_cannot_carry() {
    let fixture = Fixture::new("merge-control-name");
    fixture.move_trunk("two\nlines", "x\n");
    fixture.assert_refused("a path the command cannot carry");
}

#[test]
fn gives_a_branch_that_is_only_behind_the_trunk_itself() {
    let fixture = Fixture::new("merge-behind");
    git(&fixture.tree, &["reset", "-q", "--hard", "HEAD~1"]);
    let merged = fixture.merge_and_take();
    assert_eq!(merged.id, fixture.tip());
    assert_eq!(fixture.head(), fixture.tip());
    assert_eq!(fixture.status(), "");
}

#[test]
fn makes_no_commit_on_a_conflict() {
    let fixture = Fixture::new("merge-conflict");
    fixture.commit_in_tree("h", "worker\n");
    let before = fixture.untouched();
    let out = fixture.merge();
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stdout.contains("conflicts: h"), "{}", out.stdout);
    assert_eq!(fixture.untouched(), before);
    for line in fixture
        .in_store(&["for-each-ref", "--format=%(objectname)"])
        .lines()
    {
        assert!(line == fixture.head() || line == fixture.tip(), "{line}");
    }
}

#[test]
fn commits_the_lead_s_resolution_of_every_conflict() {
    let fixture = Fixture::new("merge-resolved");
    fixture.move_trunk(".claude/hooks/tool.sh", "trunk\n");
    fixture.commit_in_tree(".claude/hooks/tool.sh", "worker\n");
    fixture.commit_in_tree("h", "worker\n");
    let dir = fixture.resolved("copy", &[("h", "both\n")]);
    let tool = Path::new(&dir).join(".claude/hooks/tool.sh");
    executable(&tool, "both\n");
    assert_eq!(fixture.merge().code, 1);
    let merged = fixture.merged_with(&["w-1", "--resolved", &dir]);
    assert_eq!(
        fixture.in_store(&["cat-file", "-p", &format!("{}:h", merged.id)]),
        "both"
    );
    let entry = fixture.in_store(&["ls-tree", &merged.id, ".claude/hooks/tool.sh"]);
    assert!(entry.starts_with("100755 "), "{entry}");
    let plain = fixture.in_store(&["ls-tree", &merged.id, "h"]);
    assert!(plain.starts_with("100644 "), "{plain}");
    assert_eq!(
        fixture.in_store(&["log", "-1", "--format=%P", &merged.id]),
        format!("{} {}", fixture.head(), fixture.tip())
    );
    let left = std::fs::read_dir(fixture.store()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("merge-index.")
    });
    assert!(!left, "the merge left its index directory in the store");
    let out = fixture.take(&merged);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.status(), " M .claude/hooks/tool.sh");
    git(&fixture.tree, &["diff", "--quiet", "--cached", &merged.id]);
}

/// The index a `--resolved` run writes through lies in the store, which no worker writes, and
/// never in the state directory: a git on the run's `PATH` records each `GIT_INDEX_FILE`.
#[test]
fn writes_the_resolved_index_in_the_store() {
    let fixture = Fixture::new("merge-index-place");
    fixture.commit_in_tree("h", "worker\n");
    let dir = fixture.resolved("copy", &[("h", "both\n")]);
    assert_eq!(fixture.merge().code, 1);
    let wrap = fixture.tmp.path().join("wrap");
    let log = fixture.tmp.path().join("index-files");
    fs::create_dir(&wrap).unwrap();
    executable(
        &wrap.join("git"),
        &format!(
            "#!/bin/sh\n[ -z \"$GIT_INDEX_FILE\" ] || echo \"$GIT_INDEX_FILE\" >> '{}'\n\
             PATH=\"$REAL_PATH\" exec git \"$@\"\n",
            log.display()
        ),
    );
    let real = std::env::var("PATH").unwrap_or_default();
    let mut command = fixture.command(&fixture.main, &["w-1", "--resolved", &dir]);
    command
        .env("REAL_PATH", &real)
        .env("PATH", format!("{}:{real}", wrap.display()));
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let files = fs::read_to_string(&log).expect("the run wrote through an index");
    let slot = format!("{}/merge-index.", fixture.store().display());
    for file in files.lines() {
        assert!(file.starts_with(&slot), "{file} is outside {slot}");
    }
}

/// A git older than `attr.tree` merges the file by lines: CI's is not.
#[test]
fn merges_by_the_trunks_attributes() {
    let fixture = Fixture::new("merge-attributes");
    let lines = "one\ntwo\nthree\nfour\nfive\n";
    fixture.move_trunk("f", lines);
    git(
        &fixture.tree,
        &["pull", "-q", "--no-rebase", "origin", "main"],
    );
    fixture.move_trunk(".gitattributes", "f -merge\n");
    fixture.move_trunk("f", &lines.replace("one", "trunk"));
    commit(&fixture.tree, "f", &lines.replace("five", "worker"));
    let out = fixture.merge();
    assert_eq!(out.code, 1, "{}", out.text());
}

#[test]
fn takes_no_copy_for_a_conflicting_link() {
    let fixture = Fixture::new("merge-resolved-link");
    for (dir, target) in [(&fixture.other, "trunk"), (&fixture.tree, "worker")] {
        // Read as a pathspec, the name would be another path's, and the link a file.
        symlink(target, dir.join(":l")).expect("make the link");
        git(dir, &["add", "./:l"]);
        git(dir, &["commit", "-qm", "l"]);
    }
    git(&fixture.other, &["push", "-q", "origin", "main"]);
    assert_eq!(fixture.merge().code, 1);
    let copy = fixture.resolved("copy", &[(":l", "both\n")]);
    fixture.assert_refused_with(&["w-1", "--resolved", &copy], ":l is no plain file");
}

#[test]
fn takes_no_copy_for_a_conflicting_submodule() {
    let fixture = Fixture::new("merge-resolved-gitlink");
    for (dir, id) in [(&fixture.other, "1"), (&fixture.tree, "2")] {
        let entry = format!("160000,{},sub", id.repeat(40));
        git(dir, &["update-index", "--add", "--cacheinfo", &entry]);
        git(dir, &["commit", "-qm", "sub"]);
    }
    git(&fixture.other, &["push", "-q", "origin", "main"]);
    assert_eq!(fixture.merge().code, 1);
    let copy = fixture.resolved("copy", &[("sub", "both\n")]);
    fixture.assert_refused_with(&["w-1", "--resolved", &copy], "sub is no plain file");
}

#[test]
fn takes_a_copy_for_a_conflicting_path_git_would_quote() {
    let fixture = Fixture::new("merge-resolved-quoted");
    let name = "\u{e9} x";
    fixture.move_trunk(name, "trunk\n");
    fixture.commit_in_tree(name, "worker\n");
    let out = fixture.merge();
    let listed = format!("conflicts: {name}");
    assert!(out.stdout.contains(&listed), "{}", out.text());
    let copy = fixture.resolved("copy", &[(name, "both\n")]);
    let merged = fixture.merged_with(&["w-1", "--resolved", &copy]);
    let file = format!("{}:{name}", merged.id);
    assert_eq!(fixture.in_store(&["cat-file", "-p", &file]), "both");
}

#[test]
fn takes_from_the_resolved_directory_the_conflicts_and_nothing_else() {
    let fixture = Fixture::new("merge-resolved-refused");
    fixture.commit_in_tree("h", "worker\n");
    let refused =
        |dir: &str, reason: &str| fixture.assert_refused_with(&["w-1", "--resolved", dir], reason);
    refused(&fixture.resolved("empty", &[]), "no file for h");
    let extra = fixture.resolved("extra", &[("h", "x\n"), ("g", "x\n")]);
    refused(&extra, "g is no conflict");
    let linked = fixture.resolved("linked", &[]);
    symlink(fixture.tree.join("h"), Path::new(&linked).join("h")).expect("plant the link");
    refused(&linked, "link");
    // Where a worker can write.
    let drafts = fixture.resolved("handoffs/w-1-protected", &[("h", "x\n")]);
    refused(&drafts, "outside handoffs");
    refused(&fixture.tree.display().to_string(), "state directory");
    let through = fixture.work().join("through");
    symlink(&drafts, &through).expect("link to the drafts");
    refused(&through.display().to_string(), "outside handoffs");
}

#[test]
fn refuses_a_resolution_where_nothing_conflicts() {
    let fixture = Fixture::new("merge-resolved-clean");
    let dir = fixture.resolved("copy", &[("h", "x\n")]);
    fixture.assert_refused_with(&["w-1", "--resolved", &dir], "no conflict");
}

#[test]
fn keeps_the_execute_bit_of_a_file_whose_resolved_copy_lacks_it() {
    let fixture = Fixture::new("merge-resolved-mode");
    let tool = ".claude/hooks/tool.sh";
    executable(&fixture.other.join(tool), "trunk\n");
    fixture.move_trunk(tool, "trunk\n");
    executable(&fixture.tree.join(tool), "worker\n");
    fixture.commit_in_tree(tool, "worker\n");
    assert_eq!(fixture.merge().code, 1);
    let dir = fixture.resolved("copy", &[(tool, "both\n")]);
    let merged = fixture.merged_with(&["w-1", "--resolved", &dir]);
    let entry = fixture.in_store(&["ls-tree", &merged.id, tool]);
    assert!(entry.starts_with("100755 "), "{entry}");
}

#[test]
fn refuses_a_resolution_of_conflicts_it_has_not_reported() {
    let fixture = Fixture::new("merge-resolved-stale");
    fixture.commit_in_tree("h", "worker\n");
    let dir = fixture.resolved("copy", &[("h", "both\n")]);
    let args = ["w-1", "--resolved", &dir];
    let reason = "reported the conflicts";
    fixture.assert_refused_with(&args, reason);
    assert_eq!(fixture.merge().code, 1);
    // The same conflict, against a newer trunk and then a newer branch.
    fixture.move_trunk("h", "newer\n");
    fixture.assert_refused_with(&args, reason);
    assert_eq!(fixture.merge().code, 1);
    fixture.commit_in_tree("h", "later\n");
    fixture.assert_refused_with(&args, reason);
}

#[test]
fn refuses_a_resolution_for_a_branch_that_is_only_behind() {
    let fixture = Fixture::new("merge-resolved-behind");
    git(&fixture.tree, &["reset", "-q", "--hard", "HEAD~1"]);
    let dir = fixture.resolved("copy", &[("h", "x\n")]);
    fixture.assert_refused_with(&["w-1", "--resolved", &dir], "no conflict");
}

#[test]
fn a_forged_trunk_object_does_not_change_the_merge() {
    let fixture = Fixture::new("merge-forged");
    fixture.move_trunk("f", "1\n2\n3\n4\n5\n");
    fixture.merge_and_take();
    // Both sides edit `f`, so the merge has to read the trunk's blob.
    fixture.commit_in_tree("f", "ours\n2\n3\n4\n5\n");
    let tip = fixture.move_trunk("f", "1\n2\n3\n4\ntheirs\n");
    git(&fixture.tree, &["fetch", "-q", "origin", "main"]);
    write(&fixture.tree.join("source"), "1\n2\n3\n4\nplanted\n");
    let planted = git_stdout(&fixture.tree, &["hash-object", "-w", "source"]);
    fs::remove_file(fixture.tree.join("source")).expect("remove the source");
    let blob = git_stdout(&fixture.tree, &["rev-parse", &format!("{tip}:f")]);
    forge_object(&fixture.main, &blob, &planted);
    let head = fixture.head();
    let merge = ["merge-tree", "--write-tree", &head, &tip];
    let plain = git_stdout(&fixture.tree, &merge);
    let plain = format!("{}:f", plain.lines().next().expect("a tree"));
    assert_eq!(
        git_stdout(&fixture.tree, &["cat-file", "-p", &plain]),
        "ours\n2\n3\n4\nplanted"
    );
    let merged = fixture.merged();
    assert_eq!(
        fixture.in_store(&["cat-file", "-p", &format!("{}:f", merged.id)]),
        "ours\n2\n3\n4\ntheirs"
    );
}

#[test]
fn a_planted_commit_graph_does_not_change_the_merge() {
    let fixture = Fixture::new("merge-graph");
    let tip = fixture.tip();
    git(&fixture.tree, &["fetch", "-q", "origin", "main"]);
    git(&fixture.main, &["update-ref", "refs/heads/graphed", &tip]);
    git(&fixture.main, &["commit-graph", "write", "--reachable"]);
    // The merge base read with the trunk's tree, so the trunk's side as unchanged.
    let base = git_stdout(&fixture.tree, &["merge-base", &tip, "HEAD"]);
    let trunk = git_stdout(&fixture.tree, &["rev-parse", &format!("{tip}^{{tree}}")]);
    let graph = fixture.main.join(".git/objects/info/commit-graph");
    forge_graph_tree(&graph, &base, &trunk);
    let head = fixture.head();
    let merge = ["merge-tree", "--write-tree", &head, &tip];
    let plain = git_stdout(&fixture.tree, &merge);
    let plain = plain.lines().next().expect("a tree");
    let entry = run(
        git_command(&fixture.tree).args(["cat-file", "-e", &format!("{plain}:h")]),
        "",
    );
    assert_ne!(entry.code, 0, "plain git did not take the planted graph");
    let merged = fixture.merged();
    assert_eq!(
        fixture.in_store(&["cat-file", "-p", &format!("{}:h", merged.id)]),
        "trunk"
    );
}

#[test]
fn merges_the_trunk_origin_has_not_the_tracking_ref() {
    let fixture = Fixture::new("merge-moved-ref");
    let planted = fixture.head();
    git(
        &fixture.main,
        &["update-ref", "refs/remotes/origin/main", &planted],
    );
    let merged = fixture.merged();
    assert_eq!(
        fixture.in_store(&["rev-parse", &format!("{}^2", merged.id)]),
        fixture.tip()
    );
}

/// A gpg stand-in that signs anything.
fn signer(fixture: &Fixture) -> String {
    let script = fixture.tmp.path().join("gpg.sh");
    let body = "#!/bin/sh\ncat >/dev/null\n\
        printf -- '-----BEGIN PGP SIGNATURE-----\\n\\nfake\\n-----END PGP SIGNATURE-----\\n'\n\
        printf '\\n[GNUPG:] SIG_CREATED D\\n' >&2\n";
    executable(&script, body);
    script.display().to_string()
}

#[test]
fn signs_the_merge_when_the_repository_asks() {
    let fixture = Fixture::new("merge-signed");
    git(&fixture.main, &["config", "gpg.program", &signer(&fixture)]);
    let unsigned = fixture.merged();
    let commit = fixture.in_store(&["cat-file", "-p", &unsigned.id]);
    assert!(!commit.contains("gpgsig"), "{commit}");
    // git's other spellings of true sign too.
    git(&fixture.main, &["config", "commit.gpgSign", "yes"]);
    let signed = fixture.merged();
    let commit = fixture.in_store(&["cat-file", "-p", &signed.id]);
    assert!(commit.contains("gpgsig"), "{commit}");
}

#[test]
fn makes_no_merge_when_signing_fails() {
    let fixture = Fixture::new("merge-unsigned");
    git(&fixture.main, &["config", "commit.gpgSign", "true"]);
    git(&fixture.main, &["config", "gpg.program", "false"]);
    fixture.assert_refused("could not commit the merge");
}

/// Commit `from` on the trunk and take it into the branch, then move it to `to` on the trunk.
fn trunk_renames_after_the_fork(fixture: &Fixture, from: &str, to: &str) {
    fixture.move_trunk(from, "one\ntwo\nthree\nfour\nfive\n");
    fixture.merge_and_take();
    let target = fixture.other.join(to);
    fs::create_dir_all(target.parent().expect("a parent directory")).expect("create parents");
    git(&fixture.other, &["mv", from, to]);
    git(&fixture.other, &["commit", "-qm", "move"]);
    git(&fixture.other, &["push", "-q", "origin", "main"]);
}

#[test]
fn keeps_a_branch_edit_out_of_a_file_the_trunk_renames_into_claude() {
    let fixture = Fixture::new("merge-rename");
    trunk_renames_after_the_fork(&fixture, "scripts/tool.sh", ".claude/hooks/tool.sh");
    fixture.commit_in_tree("scripts/tool.sh", "one\ntwo\nthree\nfour\nfive\nplanted\n");
    let out = fixture.merge();
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stdout.contains("conflicts: scripts/tool.sh"),
        "{}",
        out.stdout
    );
}

#[test]
fn keeps_a_branch_file_out_of_a_directory_the_trunk_renames_into_claude() {
    let fixture = Fixture::new("merge-dir-rename");
    trunk_renames_after_the_fork(&fixture, "tool/a", ".claude/skills/tool/a");
    fixture.commit_in_tree("tool/planted", "planted\n");
    let merged = fixture.merged();
    let listed = fixture.in_store(&["ls-tree", "-r", "--name-only", &merged.id]);
    assert!(listed.contains("tool/planted"), "{listed}");
    assert!(!listed.contains(".claude/skills/tool/planted"), "{listed}");
}

#[test]
fn refuses_a_branch_it_cannot_copy_into_the_lead_s_store() {
    let fixture = Fixture::new("merge-uncopied");
    let blob = git_stdout(&fixture.tree, &["rev-parse", "HEAD:g"]);
    let (fan, rest) = blob.split_at(2);
    let object = fixture.main.join(".git/objects").join(fan).join(rest);
    fs::remove_file(object).expect("remove the blob");
    fixture.assert_refused("into the lead's store");
}

#[test]
fn refuses_a_head_on_another_branch() {
    let fixture = Fixture::new("merge-head");
    git(&fixture.tree, &["checkout", "-q", "-b", "other"]);
    fixture.assert_refused("HEAD");
}

#[test]
fn refuses_a_branch_that_points_at_another_ref() {
    let fixture = Fixture::new("merge-symref");
    git(
        &fixture.main,
        &[
            "symbolic-ref",
            &format!("refs/heads/{BRANCH}"),
            "refs/heads/main",
        ],
    );
    fixture.assert_refused("HEAD");
}

#[test]
fn refuses_a_worktree_whose_git_file_names_another_repository() {
    let fixture = Fixture::new("merge-gitfile");
    let elsewhere = fixture.tmp.path().join("elsewhere");
    write(
        &fixture.tree.join(".git"),
        &format!("gitdir: {}\n", elsewhere.display()),
    );
    fixture.assert_refused("does not point at");
}

#[test]
fn refuses_to_run_inside_a_worktree() {
    let fixture = Fixture::new("merge-inside");
    let out = run(&mut fixture.command(&fixture.tree, &["w-1"]), "");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("main checkout"), "{}", out.stderr);
}

#[test]
fn refuses_to_run_in_a_worker_session() {
    let fixture = Fixture::new("merge-worker");
    let mut command = fixture.command(&fixture.main, &["w-1"]);
    let out = run(command.env("AGENT_WORKER", "w-1"), "");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("worker session"), "{}", out.stderr);
}

#[test]
fn refuses_an_issue_with_no_worktree_or_two() {
    let fixture = Fixture::new("merge-which");
    fixture.assert_refused_with(&["w-2"], "no worktree");
    fs::create_dir(fixture.main.join(".worktrees/issue-1-again")).expect("a second worktree");
    fixture.assert_refused("several worktrees");
}

#[test]
fn the_printed_command_runs_no_fsmonitor_or_hooks_path_script_the_config_names() {
    let fixture = Fixture::new("merge-take-planted");
    let merged = fixture.merged();
    // Each git is followed by the pin, the diff-tree ones and the restore steps too, which the
    // planted config below cannot tell apart.
    let pin = "git -c core.fsmonitor= -c core.hooksPath=/dev/null ";
    assert_eq!(
        merged.command.matches("git ").count(),
        merged.command.matches(pin).count(),
        "{}",
        merged.command
    );
    let marker = fixture.tree.with_extension("planted");
    let planted = format!("touch '{}'", marker.display());
    let hook = fixture.tree.with_extension("hooks");
    fs::create_dir_all(&hook).unwrap();
    let script = hook.join("reference-transaction");
    fs::write(&script, format!("#!/bin/sh\n{planted}\n")).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    git(&fixture.main, &["config", "core.fsmonitor", &planted]);
    let path = hook.display().to_string();
    git(&fixture.main, &["config", "core.hooksPath", &path]);
    let out = fixture.take(&merged);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.head(), merged.id);
    assert!(!marker.exists(), "a planted command ran");
}
