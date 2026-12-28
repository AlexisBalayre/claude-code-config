mod common;

use common::{
    executable, git, git_command, git_stdout, hook, path_with, run, write, Output, TempDir,
};
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const INSTALL: &str = "mkdir -p node_modules && echo installed >node_modules/pkg && echo \"install ${GIT_INDEX_FILE-clean}\" >>\"$LOG\"";
const STUB: &str = "#!/bin/sh\necho \"$1\" >>\"$LOG\"\n";

fn profile() -> String {
    // The stubs log outside the checkout, which only an unsandboxed install reaches.
    format!(
        "SOURCE_EXTENSIONS=ts\nLINT_CMD='stub lint'\nDEPS_LOCKFILES=lock\nDEPS_DIRS=node_modules\nINSTALL_CMD='{INSTALL}'\n"
    )
}

/// Whether the scratch filesystem clones: APFS on macOS; on Linux only btrfs, XFS and the like.
fn clones(dir: &Path) -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    write(&dir.join("probe"), "x\n");
    common::spawning(|| {
        Command::new("cp")
            .args(["--reflink=always", "probe", "probe-copy"])
            .current_dir(dir)
            .output()
    })
    .is_ok_and(|out| out.status.success())
}

struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    wt: PathBuf,
}

impl Fixture {
    /// Build a main checkout with installed dependencies and a worktree of it with none.
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the scratch dir");
        executable(&root.join("bin/stub"), STUB);
        let main = root.join("main");
        git(&root, &["init", "-q", "-b", "main", "main"]);
        write(&main.join(".gitignore"), "node_modules/\n.worktrees/\n");
        write(&main.join(".claude/project.env"), &profile());
        write(&main.join("lock"), "v1\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "init"]);
        write(&main.join("node_modules/pkg"), "main\n");
        git(
            &main,
            &["worktree", "add", "-q", "-b", "feature/x", ".worktrees/x"],
        );
        let wt = main.join(".worktrees/x");
        Fixture { tmp, main, wt }
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let root = self.tmp.path().canonicalize().expect("the scratch dir");
        let mut command = hook(args[0]);
        command
            .args(&args[1..])
            .current_dir(dir)
            .env("PATH", path_with(&[&root.join("bin")]))
            .env("LOG", root.join("log"))
            .env("AGENT_WORK", root.join("work"))
            .env("VERIFY_SANDBOX", "off");
        command
    }

    fn call(&self, dir: &Path, args: &[&str]) -> Output {
        run(&mut self.command(dir, args), "")
    }

    fn ensure(&self, dir: &Path) -> Output {
        self.call(dir, &["ensure-deps"])
    }

    fn green(&self, dir: &Path) {
        let out = self.ensure(dir);
        assert_eq!(out.code, 0, "{}", out.text());
    }

    /// The commands the install and the stub ran, in order.
    fn log(&self) -> String {
        fs::read_to_string(self.tmp.path().join("log")).unwrap_or_default()
    }

    fn clear_log(&self) {
        let _ = fs::remove_file(self.tmp.path().join("log"));
    }

    /// What a match leaves in the worktree: main's file where the filesystem clones.
    fn matched(&self) -> &'static str {
        if clones(self.tmp.path()) {
            "main\n"
        } else {
            "installed\n"
        }
    }
}

fn pkg(dir: &Path) -> String {
    fs::read_to_string(dir.join("node_modules/pkg")).unwrap_or_default()
}

/// Commit `lock` as the lockfile of `dir` and return the commit's id.
fn commit_lock(dir: &Path, lock: &str) -> String {
    write(&dir.join("lock"), lock);
    git(dir, &["commit", "-qam", "lock", "--allow-empty"]);
    head(dir)
}

fn head(dir: &Path) -> String {
    git_stdout(dir, &["rev-parse", "HEAD"])
}

fn refused(out: &Output, why: &str) {
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains(why), "{}", out.text());
}

#[test]
fn a_matching_lockfile_clones_the_main_checkouts_folders() {
    let fixture = Fixture::new("deps-clone");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), fixture.matched());
    assert_eq!(fixture.log().is_empty(), clones(fixture.tmp.path()));
    write(&fixture.wt.join("node_modules/pkg"), "edited\n");
    assert_eq!(pkg(&fixture.main), "main\n");
}

#[test]
fn a_matching_lockfile_clones_past_the_launchers_placeholder() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("deps-placeholder");
    let stamp = fixture.tmp.path().join("work/deps-stamp");
    write(&stamp, "none\n");
    // Whatever the umask: a stamp another user can write is refused.
    fs::set_permissions(&stamp, fs::Permissions::from_mode(0o600)).expect("mode");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), fixture.matched());
    assert_eq!(fixture.log().is_empty(), clones(fixture.tmp.path()));
}

#[test]
fn a_second_run_with_nothing_changed_does_nothing() {
    let fixture = Fixture::new("deps-noop");
    fixture.green(&fixture.wt);
    write(&fixture.wt.join("node_modules/pkg"), "edited\n");
    fixture.clear_log();
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), "edited\n");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_lockfile_changed_during_the_install_is_installed_again() {
    let fixture = Fixture::new("deps-moved");
    // Stands in for a pull or an editor save while a long install runs.
    let changing = profile().replace("&& echo \"install", "&& echo v2 >lock && echo \"install");
    write(&fixture.main.join(".claude/project.env"), &changing);
    for _ in 0..3 {
        fixture.green(&fixture.main);
    }
    assert_eq!(fixture.log(), "install clean\ninstall clean\n");
}

#[test]
fn a_removed_folder_comes_back() {
    let fixture = Fixture::new("deps-removed");
    fixture.green(&fixture.wt);
    fs::remove_dir_all(fixture.wt.join("node_modules")).expect("remove the folder");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), fixture.matched());
}

#[test]
fn a_mismatch_in_the_main_checkout_installs() {
    let fixture = Fixture::new("deps-main");
    fixture.green(&fixture.main);
    assert_eq!(pkg(&fixture.main), "installed\n");
    write(&fixture.main.join("lock"), "v2\n");
    fixture.clear_log();
    fixture.green(&fixture.main);
    assert_eq!(fixture.log(), "install clean\n");
    let out = fixture.call(&fixture.main, &["ensure-deps", "--install"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "install clean\ninstall clean\n");
}

#[test]
fn a_differing_lockfile_in_a_worktree_is_never_installed_unasked() {
    let fixture = Fixture::new("deps-unread");
    fixture.green(&fixture.wt);
    fixture.clear_log();
    for command in ["ensure-deps", "verify"] {
        let read = commit_lock(&fixture.wt, "v2\n");
        let out = fixture.call(&fixture.wt, &[command]);
        refused(&out, &format!("ensure-deps --install {read}"));
        assert!(
            out.stderr.contains(&format!(
                "\n  .claude/bin/claude-hooks ensure-deps --install {read}"
            )),
            "{}",
            out.text()
        );
        assert!(out.stderr.contains(INSTALL), "{}", out.text());
        assert!(out.stderr.contains("lock"), "{}", out.text());
        // The stash stack is shared by every worktree, so a bare pop can take another's entry.
        assert!(
            out.stderr.contains("git stash push -u -m <tag>"),
            "{}",
            out.text()
        );
        assert!(
            out.stderr.contains("git stash apply <sha>"),
            "{}",
            out.text()
        );
        assert_eq!(fixture.log(), "", "{command}");
    }
}

#[test]
fn the_install_flag_installs_a_differing_lockfile_and_the_next_gate_passes() {
    let fixture = Fixture::new("deps-flag");
    let read = commit_lock(&fixture.wt, "v2\n");
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(pkg(&fixture.wt), "installed\n");
    fixture.clear_log();
    fixture.green(&fixture.wt);
    assert_eq!(fixture.log(), "");
}

#[test]
fn the_install_flag_with_an_empty_install_command_runs_nothing_and_stamps_nothing() {
    let fixture = Fixture::new("deps-empty-install");
    let empty = profile().replace(INSTALL, "");
    assert_ne!(empty, profile(), "the profile names no install command");
    write(&fixture.main.join(".claude/project.env"), &empty);
    write(&fixture.wt.join("lock"), "v2\n");
    git(&fixture.wt, &["commit", "-qam", "empty install"]);
    let read = head(&fixture.wt);
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "");
    assert_eq!(pkg(&fixture.wt), "");
    let git_dir = git_stdout(&fixture.wt, &["rev-parse", "--absolute-git-dir"]);
    assert!(!Path::new(&git_dir).join("deps-stamp").exists());
}

#[test]
fn a_worktree_install_needs_the_commit_that_was_read() {
    let fixture = Fixture::new("deps-which");
    let older = head(&fixture.wt);
    commit_lock(&fixture.wt, "v2\n");
    let bare = fixture.call(&fixture.wt, &["ensure-deps", "--install"]);
    refused(&bare, "name the commit");
    let stale = fixture.call(&fixture.wt, &["ensure-deps", "--install", &older]);
    refused(&stale, "HEAD is not");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_worktree_install_refuses_files_that_differ_from_the_commit() {
    let fixture = Fixture::new("deps-differs");
    let read = commit_lock(&fixture.wt, "v2\n");
    let install = || fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    write(&fixture.wt.join("lock"), "v3\n");
    refused(&install(), "lock differs from commit");

    // A replace ref must not make the commit read as what is on disk.
    let other = commit_lock(&fixture.wt, "v3\n");
    git(&fixture.wt, &["reset", "-q", "--soft", &read]);
    git(&fixture.wt, &["replace", &read, &other]);
    refused(&install(), "lock differs from commit");
    git(&fixture.wt, &["replace", "-d", &read]);

    fs::remove_file(fixture.wt.join("lock")).expect("remove the lockfile");
    write(&fixture.tmp.path().join("same"), "v2\n");
    symlink(fixture.tmp.path().join("same"), fixture.wt.join("lock")).expect("link");
    refused(&install(), "lock differs from commit");
    fs::remove_file(fixture.wt.join("lock")).expect("remove the link");
    write(&fixture.wt.join("lock"), "v2\n");

    let changed = profile().replace("echo installed", "echo other");
    write(&fixture.wt.join(".claude/project.env"), &changed);
    refused(&install(), "project.env differs from commit");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_worktree_install_refuses_a_lockfile_that_changed_while_it_was_checked() {
    let fixture = Fixture::new("deps-flip");
    let read = commit_lock(&fixture.wt, "v2\n");
    let lock = fixture.wt.join("lock");
    write(&lock, "v3\n");
    // Puts the committed lockfile back between the state's read and the check, as the store
    // fetches the commit.
    let stub = format!(
        "#!/bin/sh\ncase \" $* \" in *\" fetch \"*) echo v2 >'{}' ;; esac\nPATH=${{PATH#*:}}\nexec git \"$@\"\n",
        lock.display()
    );
    executable(&fixture.tmp.path().join("bin/git"), &stub);
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    refused(&out, "changed while they were checked");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_worktree_install_reads_the_commit_from_the_leads_store() {
    let fixture = Fixture::new("deps-forged");
    let read = commit_lock(&fixture.wt, "v2\n");
    let install = || fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    let out = install();
    assert_eq!(out.code, 0, "{}", out.text());
    fixture.clear_log();

    // A worker can rewrite the shared object that answers for the commit.
    let forged = commit_lock(&fixture.wt, "v3\n");
    git(&fixture.wt, &["reset", "-q", "--soft", &read]);
    let object = |id: &str| {
        let objects = fixture.main.join(".git/objects");
        objects.join(&id[..2]).join(&id[2..])
    };
    fs::remove_file(object(&read)).expect("remove the object");
    fs::copy(object(&forged), object(&read)).expect("forge the object");
    refused(&install(), "lock differs from commit");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_worktree_install_accepts_a_lockfile_key_written_with_a_dot_slash() {
    let fixture = Fixture::new("deps-dot-slash");
    let env = fixture.wt.join(".claude/project.env");
    let keys = fs::read_to_string(&env).expect("read project.env");
    write(
        &env,
        &keys.replace("DEPS_LOCKFILES=lock", "DEPS_LOCKFILES=./lock"),
    );
    let read = commit_lock(&fixture.wt, "v2\n");
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_worktree_install_refuses_a_tree_with_changes_or_untracked_files() {
    let fixture = Fixture::new("deps-unclean");
    let read = commit_lock(&fixture.wt, "v2\n");
    let install = || fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    write(&fixture.wt.join(".npmrc"), "x\n");
    refused(&install(), ".npmrc");
    // Neither an exclude file nor an index bit a worker writes may hide a file.
    write(&fixture.main.join(".git/info/exclude"), ".npmrc\n");
    refused(&install(), ".npmrc");
    fs::remove_file(fixture.wt.join(".npmrc")).expect("remove the file");

    let ignore = fixture.wt.join(".gitignore");
    write(&ignore, "node_modules/\n.worktrees/\n#x\n");
    refused(&install(), ".gitignore");
    git(
        &fixture.wt,
        &["update-index", "--assume-unchanged", ".gitignore"],
    );
    refused(&install(), ".gitignore");
    assert_eq!(fixture.log(), "");

    write(&ignore, "node_modules/\n.worktrees/\n");
    write(&fixture.wt.join("node_modules/ignored"), "x\n");
    let out = install();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_worktree_install_compares_the_tree_with_its_attributes_off() {
    let fixture = Fixture::new("deps-attributes");
    let manifest = fixture.wt.join("package.json");
    write(
        &fixture.wt.join(".gitattributes"),
        "package.json ident -text\n",
    );
    write(&manifest, "{\"description\": \"$Id$\"}\n");
    write(&fixture.wt.join("go.mod"), "module m\n");
    git(&fixture.wt, &["add", "-A"]);
    let read = commit_lock(&fixture.wt, "v2\n");
    let root = fixture.tmp.path().canonicalize().expect("the scratch dir");
    write(&root.join("gitconfig"), "[core]\n\tautocrlf = true\n");
    let install = || {
        let mut command = hook("ensure-deps");
        command
            .args(["--install", &read])
            .current_dir(&fixture.wt)
            .env("PATH", path_with(&[&root.join("bin")]))
            .env("LOG", root.join("log"))
            .env("AGENT_WORK", root.join("work"))
            .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"));
        run(&mut command, "")
    };
    // `ident` collapses all of this back to `$Id$` as git compares.
    write(&manifest, "{\"description\": \"$Id: \\\"unread\\\" $\"}\n");
    refused(&install(), "package.json");
    write(&manifest, "{\"description\": \"$Id$\"}\n");
    // So does the user's own `core.autocrlf` with a carriage return.
    write(&fixture.wt.join("go.mod"), "module m\r\n");
    refused(&install(), "go.mod");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_worktree_install_refuses_a_package_that_ignores_itself() {
    let fixture = Fixture::new("deps-self-ignored");
    write(&fixture.wt.join("pkg/package.json"), "{}\n");
    git(&fixture.wt, &["add", "pkg"]);
    let read = commit_lock(&fixture.wt, "v2\n");
    let install = || fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    // A folder that ignores itself, which a workspace glob would still install: the manifest
    // is beside the file, below it in another letter case, or already committed.
    for (folder, manifest) in [
        ("packages/evil", "package.json"),
        ("packages/deep", "evil/Package.json"),
        ("pkg", "pyproject.toml"),
    ] {
        let ignore = fixture.wt.join(folder).join(".gitignore");
        write(&ignore, "*\n");
        write(&fixture.wt.join(folder).join(manifest), "{}\n");
        refused(&install(), &format!("{folder}/.gitignore"));
        fs::remove_file(ignore).expect("remove the ignore file");
        if folder != "pkg" {
            fs::remove_dir_all(fixture.wt.join(folder)).expect("remove the folder");
        }
    }
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_worktree_install_refuses_an_ignored_file_outside_the_dependency_folders() {
    let fixture = Fixture::new("deps-ignored");
    write(
        &fixture.wt.join(".gitignore"),
        "node_modules/\n.worktrees/\n.npmrc\n.ruff_cache/\n",
    );
    let read = commit_lock(&fixture.wt, "v2\n");
    let install = || fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    write(&fixture.wt.join(".npmrc"), "x\n");
    refused(&install(), ".npmrc");
    fs::remove_file(fixture.wt.join(".npmrc")).expect("remove the file");
    write(&fixture.wt.join(".ruff_cache/0.1/entry"), "x\n");
    refused(&install(), ".ruff_cache/0.1/entry");
    assert_eq!(fixture.log(), "");
    fs::remove_dir_all(fixture.wt.join(".ruff_cache")).expect("remove the cache");
    // A name the worker picks cannot add a line to the listing.
    let forged = fixture.wt.join(".ruff_cache/a\nforged");
    write(&forged, "x\n");
    let out = install();
    refused(&out, "a\\nforged");
    assert!(!out.stderr.contains("\nforged"), "{}", out.text());
    fs::remove_dir_all(fixture.wt.join(".ruff_cache")).expect("remove the cache");
    write(&fixture.wt.join("node_modules/dep/.gitignore"), "*\n");
    let out = install();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_worktree_install_refuses_a_folder_it_cannot_read_and_passes_the_launchers_binary() {
    use std::os::unix::fs::PermissionsExt;
    // Root reads a folder whatever its mode.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root");
        return;
    }
    let fixture = Fixture::new("deps-unreadable");
    write(
        &fixture.wt.join(".gitignore"),
        "node_modules/\n.worktrees/\n.npmrc\n.claude/bin/\n",
    );
    let read = commit_lock(&fixture.wt, "v2\n");
    let install = || fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    let hidden = fixture.wt.join("hidden");
    // A folder whose path ends in the other's must still be listed.
    let nested = fixture.wt.join("x/hidden");
    let folders = [&hidden, &nested];
    for folder in folders {
        write(&folder.join(".npmrc"), "x\n");
        fs::set_permissions(folder, fs::Permissions::from_mode(0o311)).expect("chmod");
    }
    let out = install();
    for folder in folders {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).expect("chmod back");
    }
    refused(&out, "hidden/");
    // Two listings open each folder, and the refusal names each once.
    let named = out.stderr.matches("hidden/ (git cannot open it)").count();
    assert_eq!(named, 2, "{}", out.text());
    assert_eq!(fixture.log(), "");
    fs::remove_dir_all(&hidden).expect("remove the folder");
    fs::remove_dir_all(fixture.wt.join("x")).expect("remove the nested folder");
    write(&fixture.wt.join(".claude/bin/claude-hooks"), "x\n");
    let out = install();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_worktree_install_removes_what_the_worker_left_in_the_dependency_folders() {
    let fixture = Fixture::new("deps-cleared");
    let read = commit_lock(&fixture.wt, "v2\n");
    write(&fixture.wt.join("node_modules/planted"), "x\n");
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!fixture.wt.join("node_modules/planted").exists());
    assert_eq!(pkg(&fixture.wt), "installed\n");
}

#[test]
fn a_worktree_install_checks_every_folder_before_it_clears_the_first() {
    let fixture = Fixture::new("deps-two-folders");
    let outside = fixture.tmp.path().join("outside");
    write(&outside.join("keep"), "x\n");
    write(
        &fixture.wt.join(".gitignore"),
        "node_modules/\n.cache\n.worktrees/\n",
    );
    let text = profile().replace("DEPS_DIRS=node_modules", "DEPS_DIRS=node_modules .cache");
    write(&fixture.main.join(".claude/project.env"), &text);
    let read = commit_lock(&fixture.wt, "v2\n");
    write(&fixture.wt.join("node_modules/planted"), "x\n");
    symlink(&outside, fixture.wt.join(".cache")).expect("link");
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    refused(&out, ".cache");
    // The first folder is whole, and no stamp says an install began.
    assert!(fixture.wt.join("node_modules/planted").exists());
    let stamp = fs::read_to_string(fixture.main.join(".git/worktrees/x/deps-stamp"));
    assert_ne!(stamp.as_deref().unwrap_or(""), "installing\n");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_failed_clear_leaves_the_installing_stamp_over_the_half_cleared_folders() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("deps-clear-fails");
    write(
        &fixture.wt.join(".gitignore"),
        "node_modules/\n.cache\n.worktrees/\n",
    );
    let text = profile().replace("DEPS_DIRS=node_modules", "DEPS_DIRS=node_modules .cache");
    write(&fixture.main.join(".claude/project.env"), &text);
    let read = commit_lock(&fixture.wt, "v2\n");
    write(&fixture.wt.join("node_modules/planted"), "x\n");
    // A folder git can list but whose content cannot be removed: the second clear fails.
    let stuck = fixture.wt.join(".cache/sub");
    write(&stuck.join("kept"), "x\n");
    fs::set_permissions(&stuck, fs::Permissions::from_mode(0o555)).expect("chmod");
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    fs::set_permissions(&stuck, fs::Permissions::from_mode(0o755)).expect("chmod back");
    refused(&out, ".cache");
    assert!(!fixture.wt.join("node_modules/planted").exists());
    let stamp = fs::read_to_string(fixture.main.join(".git/worktrees/x/deps-stamp"));
    assert_eq!(stamp.as_deref().unwrap_or(""), "installing\n");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_commit_id_is_refused_outside_a_worktree() {
    let fixture = Fixture::new("deps-id-in-main");
    let id = head(&fixture.main);
    refused(
        &fixture.call(&fixture.main, &["ensure-deps", "--install", &id]),
        "a commit id is for a .worktrees tree",
    );
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_worktree_install_refuses_a_dependency_folder_that_is_a_link() {
    let fixture = Fixture::new("deps-linked");
    let read = commit_lock(&fixture.wt, "v2\n");
    let outside = fixture.tmp.path().join("outside");
    write(&outside.join("keep"), "x\n");
    symlink(&outside, fixture.wt.join("node_modules")).expect("link");
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    refused(&out, "node_modules");
    assert!(outside.join("keep").exists());
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_worktree_install_refuses_a_submodule_that_is_not_empty() {
    let fixture = Fixture::new("deps-submodule");
    let at = fixture.wt.join("vendor/ui");
    fs::create_dir_all(&at).expect("the submodule's folder");
    let link = format!("160000,{},vendor/ui", head(&fixture.wt));
    git(
        &fixture.wt,
        &["update-index", "--add", "--cacheinfo", &link],
    );
    let read = commit_lock(&fixture.wt, "v2\n");
    let install = || fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    // No listing of the tree looks inside it.
    write(&at.join("package.json"), "{}\n");
    refused(&install(), "vendor/ui");
    fs::remove_dir_all(&at).expect("remove the folder");
    write(&at, "x\n");
    refused(&install(), "vendor/ui");
    fs::remove_file(&at).expect("remove the file");
    let empty = fixture.tmp.path().join("empty");
    fs::create_dir(&empty).expect("a folder outside the tree");
    symlink(&empty, &at).expect("link the submodule's path");
    refused(&install(), "vendor/ui");
    assert_eq!(fixture.log(), "");

    // Missing, then empty as `git worktree add` leaves it.
    fs::remove_file(&at).expect("remove the link");
    let out = install();
    assert_eq!(out.code, 0, "{}", out.text());
    fs::create_dir(&at).expect("the empty folder");
    let out = install();
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn an_uncommitted_lockfile_or_profile_is_to_be_committed_first() {
    let fixture = Fixture::new("deps-uncommitted");
    let asked = |file: &str| {
        let out = fixture.ensure(&fixture.wt);
        refused(&out, "commit them first");
        assert!(out.stderr.contains(file), "{}", out.text());
        assert!(!out.stderr.contains("--install"), "{}", out.text());
    };
    write(&fixture.wt.join("lock"), "v2\n");
    asked("lock");
    git(&fixture.wt, &["add", "lock"]);
    asked("lock");
    git(&fixture.wt, &["commit", "-qm", "lock"]);
    let changed = profile().replace("echo installed", "echo other");
    write(&fixture.wt.join(".claude/project.env"), &changed);
    asked(".claude/project.env");
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_link_planted_beside_the_stamp_is_not_written_through() {
    let fixture = Fixture::new("deps-stamp-new-link");
    let outside = fixture.tmp.path().join("outside");
    write(&outside, "keep\n");
    let planted = fixture.main.join(".git/worktrees/x/deps-stamp.new");
    symlink(&outside, planted).expect("plant the link");
    fixture.green(&fixture.wt);
    assert_eq!(fs::read_to_string(&outside).unwrap_or_default(), "keep\n");
}

#[test]
fn a_link_planted_at_the_stamp_is_not_written_through() {
    let fixture = Fixture::new("deps-stamp-link");
    let outside = fixture.tmp.path().join("outside");
    write(&outside, "keep\n");
    let stamp = fixture.main.join(".git/worktrees/x/deps-stamp");
    symlink(&outside, &stamp).expect("plant the link");
    fixture.green(&fixture.wt);
    assert_eq!(fs::read_to_string(&outside).unwrap_or_default(), "keep\n");
    assert!(!stamp.is_symlink());
}

#[test]
fn a_worktrees_stamp_is_replaced_and_not_written_into() {
    let fixture = Fixture::new("deps-wt-replaced");
    let stamp = fixture.main.join(".git/worktrees/x/deps-stamp");
    write(&stamp, "old\n");
    // Held open, not hard-linked: a second link alone would make any writer rename.
    let old = fs::File::open(&stamp).expect("open");
    fixture.green(&fixture.wt);
    assert_eq!(std::io::read_to_string(old).expect("read"), "old\n");
}

#[test]
fn mains_stamp_is_written_outside_its_git_directory_and_read_nonblocking() {
    let fixture = Fixture::new("deps-main-stamp");
    let out = fixture.call(&fixture.main, &["ensure-deps"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let root = fixture.tmp.path().canonicalize().expect("the scratch dir");
    assert!(root.join("work/deps-stamp").is_file());
    assert!(!fixture.main.join(".git/deps-stamp").exists());
}

#[test]
fn mains_gate_fills_an_empty_stamp_once_and_then_installs_nothing() {
    use std::os::unix::fs::MetadataExt;
    let fixture = Fixture::new("deps-main-empty");
    let work = fixture
        .tmp
        .path()
        .canonicalize()
        .expect("scratch")
        .join("work");
    let stamp = work.join("deps-stamp");
    write(&stamp, "");
    let inode = fs::metadata(&stamp).expect("stat").ino();
    assert_eq!(fixture.call(&fixture.main, &["ensure-deps"]).code, 0);
    let once = fixture.log();
    assert!(!once.is_empty(), "the first run installs");
    assert_ne!(fs::read_to_string(&stamp).expect("read"), "");
    assert_eq!(fixture.call(&fixture.main, &["ensure-deps"]).code, 0);
    assert_eq!(fixture.log(), once, "the second run installs nothing");
    assert_eq!(fs::metadata(&stamp).expect("stat").ino(), inode);
}

#[test]
fn a_group_writable_stamp_in_mains_own_gate_installs_again() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("deps-main-mode");
    let stamp = fixture
        .tmp
        .path()
        .canonicalize()
        .expect("scratch")
        .join("work/deps-stamp");
    assert_eq!(fixture.call(&fixture.main, &["ensure-deps"]).code, 0);
    assert_eq!(fixture.call(&fixture.main, &["ensure-deps"]).code, 0);
    let once = fixture.log();
    fs::set_permissions(&stamp, fs::Permissions::from_mode(0o666)).expect("mode");
    assert_eq!(fixture.call(&fixture.main, &["ensure-deps"]).code, 0);
    assert_ne!(
        fixture.log(),
        once,
        "the refused stamp must not skip the install"
    );
}

#[test]
fn a_fifo_at_mains_stamp_does_not_hang_the_gate() {
    let fixture = Fixture::new("deps-main-fifo");
    let root = fixture.tmp.path().canonicalize().expect("the scratch dir");
    fs::create_dir_all(root.join("work")).expect("state");
    let made = Command::new("mkfifo")
        .arg(root.join("work/deps-stamp"))
        .status();
    assert!(made.is_ok_and(|status| status.success()), "mkfifo");
    let out = fixture.call(&fixture.main, &["ensure-deps"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(root.join("work/deps-stamp").is_file());
}

#[test]
fn a_leftover_staging_folder_is_removed() {
    let fixture = Fixture::new("deps-leftover");
    let staging = fixture.wt.join(".node_modules.deps-staging");
    let old = fixture.wt.join(".node_modules.deps-old");
    write(&staging.join("half"), "half\n");
    write(&old.join("half"), "half\n");
    // A folder to rename aside, which a non-empty leftover would block.
    write(&fixture.wt.join("node_modules/stale"), "stale\n");
    fixture.green(&fixture.wt);
    assert!(!staging.exists());
    assert!(!old.exists());
    assert_eq!(pkg(&fixture.wt), fixture.matched());
}

#[test]
fn a_staging_path_that_cannot_be_removed_installs() {
    let fixture = Fixture::new("deps-blocked");
    write(&fixture.wt.join(".node_modules.deps-staging"), "a file\n");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), "installed\n");
}

const WORKTREE: &str = ".git/worktrees/x";

/// Hold the lock another run would hold on `git_dir`, a git directory under main.
fn locked(fixture: &Fixture, git_dir: &str, how: libc::c_int) -> fs::File {
    let dir = fs::File::open(fixture.main.join(git_dir)).expect("the git directory");
    assert_eq!(unsafe { libc::flock(dir.as_raw_fd(), how) }, 0);
    dir
}

/// Run `command` in the worktree while `lock` is held, for `patience` at most, then drop the
/// lock. Return whether the run ended while it was held, and its output.
fn while_held(fixture: &Fixture, lock: fs::File, command: &str, patience: u64) -> (bool, Output) {
    std::thread::scope(|scope| {
        let run = scope.spawn(|| fixture.call(&fixture.wt, &[command]));
        let from = Instant::now();
        while !run.is_finished() && from.elapsed() < Duration::from_secs(patience) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let ended = run.is_finished();
        drop(lock);
        (ended, run.join().expect("the run"))
    })
}

/// Assert that a gate in the worktree ends only once `lock` is dropped. The lock is dropped
/// once the run has said it waits, so a slow start cannot beat the test to it.
fn waits_for(fixture: &Fixture, lock: fs::File) {
    let err = fixture.tmp.path().join("wait-err");
    let mut run = common::spawning(|| {
        fixture
            .command(&fixture.wt, &["ensure-deps"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(&err).expect("create the err file"))
            .spawn()
            .expect("start the gate")
    });
    let said = |text: &str| text.contains("waiting for the lock on");
    let from = Instant::now();
    // A run that waits says on what: anything that opens the folder can hold its lock.
    while !said(&fs::read_to_string(&err).unwrap_or_default()) {
        let ended = run.try_wait().expect("poll the gate");
        let seen = fs::read_to_string(&err).unwrap_or_default();
        assert!(ended.is_none(), "ended while the lock was held: {seen}");
        assert!(
            from.elapsed() < Duration::from_secs(60),
            "never waited: {seen}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // It has said it waits; hold the lock a moment longer to see that it does not slip past.
    std::thread::sleep(Duration::from_millis(300));
    let ended = run.try_wait().expect("poll the gate");
    drop(lock);
    let status = run.wait().expect("wait for the gate");
    let seen = fs::read_to_string(&err).unwrap_or_default();
    assert!(ended.is_none(), "ended while the lock was held: {seen}");
    assert_eq!(status.code(), Some(0), "{seen}");
}

#[test]
fn a_gate_waits_for_the_run_that_holds_the_tree() {
    let fixture = Fixture::new("deps-wait");
    waits_for(&fixture, locked(&fixture, WORKTREE, libc::LOCK_EX));
}

#[test]
fn a_gate_waits_for_the_main_checkouts_run_before_it_clones() {
    let fixture = Fixture::new("deps-wait-main");
    waits_for(&fixture, locked(&fixture, ".git", libc::LOCK_EX));
}

#[test]
fn a_gate_refuses_once_the_lock_stays_held_past_the_wait() {
    let fixture = Fixture::new("deps-wait-limit");
    let lock = locked(&fixture, WORKTREE, libc::LOCK_EX);
    let (ended, out) = while_held(&fixture, lock, "ensure-deps", 50);
    assert!(ended, "{}", out.text());
    refused(&out, "still held after 30 s");
}

#[test]
fn another_worktrees_clone_does_not_hold_a_gate_up() {
    let fixture = Fixture::new("deps-shared");
    let lock = locked(&fixture, ".git", libc::LOCK_SH);
    let (ended, out) = while_held(&fixture, lock, "ensure-deps", 30);
    assert!(ended, "{}", out.text());
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn the_stop_hook_skips_a_tree_another_run_holds() {
    let fixture = Fixture::new("deps-busy");
    write(&fixture.wt.join("a.ts"), "let a\n");
    for git_dir in [WORKTREE, ".git"] {
        let lock = locked(&fixture, git_dir, libc::LOCK_EX);
        let (ended, out) = while_held(&fixture, lock, "quality-checks", 30);
        assert!(ended, "{}", out.text());
        refused(&out, "another");
    }
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_workers_pre_commit_warns_and_still_lints_where_verify_refuses() {
    let fixture = Fixture::new("deps-worker");
    commit_lock(&fixture.wt, "v2\n");
    let root = fixture.tmp.path().canonicalize().expect("the scratch dir");
    let worker = |subcommand: &str| {
        let mut command = hook(subcommand);
        command
            .current_dir(&fixture.wt)
            .env("PATH", path_with(&[&root.join("bin")]))
            .env("LOG", root.join("log"))
            .env("AGENT_WORKER", "w-1")
            .env("VERIFY_SANDBOX", "off");
        run(&mut command, "")
    };
    refused(&worker("verify"), "ensure-deps --install");
    write(&fixture.wt.join("a.ts"), "let a\n");
    git(&fixture.wt, &["add", "a.ts"]);
    let own = fixture.call(&fixture.wt, &["pre-commit"]);
    assert_eq!(own.code, 1, "{}", own.text());
    let out = worker("pre-commit");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.contains("WARNING"), "{}", out.text());
    assert_eq!(fixture.log(), "lint\n");
}

#[test]
fn a_linked_lockfile_in_a_worktree_is_not_a_match() {
    let fixture = Fixture::new("deps-linked-lock");
    fs::remove_file(fixture.wt.join("lock")).expect("remove the lockfile");
    symlink(fixture.main.join("lock"), fixture.wt.join("lock")).expect("link");
    refused(&fixture.ensure(&fixture.wt), "commit them first");
}

#[test]
fn a_worktree_that_changes_the_keys_is_read_as_the_main_checkout_has_them() {
    let fixture = Fixture::new("deps-keys");
    for (key, value) in [
        ("echo installed", "echo other"),
        ("DEPS_LOCKFILES=lock", "DEPS_LOCKFILES=.gitignore"),
    ] {
        let text = profile().replace(key, value);
        write(&fixture.wt.join(".claude/project.env"), &text);
        fixture.green(&fixture.wt);
    }
    assert_eq!(pkg(&fixture.wt), fixture.matched());
    assert!(!fixture.log().contains("other"), "{}", fixture.log());
}

#[test]
fn a_changed_dependency_key_alone_installs_again() {
    let fixture = Fixture::new("deps-key-change");
    fixture.green(&fixture.main);
    write(&fixture.main.join("other-lock"), "v1\n");
    let mut text = profile();
    for (from, to) in [
        (
            "DEPS_DIRS=node_modules",
            "DEPS_DIRS='node_modules web/node_modules'",
        ),
        ("DEPS_LOCKFILES=lock", "DEPS_LOCKFILES='lock other-lock'"),
    ] {
        text = text.replace(from, to);
        write(&fixture.main.join(".claude/project.env"), &text);
        fixture.clear_log();
        fixture.green(&fixture.main);
        assert_eq!(fixture.log(), "install clean\n", "{to}");
    }
}

#[test]
fn a_failed_install_runs_again_and_leaves_main_uncloned() {
    let fixture = Fixture::new("deps-failed");
    let broken = profile().replace(INSTALL, "echo tried >>\"$LOG\"; false");
    write(&fixture.main.join(".claude/project.env"), &broken);
    write(&fixture.wt.join(".claude/project.env"), &broken);
    for _ in 0..2 {
        refused(&fixture.ensure(&fixture.main), "INSTALL_CMD failed");
    }
    refused(&fixture.ensure(&fixture.wt), "INSTALL_CMD failed");
    assert_eq!(fixture.log(), "tried\ntried\ntried\n");
    assert!(!fixture.wt.join("node_modules").exists());
}

#[test]
fn a_virtualenv_is_installed_not_cloned() {
    let fixture = Fixture::new("deps-venv");
    write(&fixture.main.join("node_modules/pyvenv.cfg"), "home = /x\n");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), "installed\n");
}

#[test]
fn a_main_checkout_whose_folders_are_behind_its_lockfile_is_not_cloned() {
    let fixture = Fixture::new("deps-stale-main");
    fixture.green(&fixture.main);
    write(&fixture.main.join("node_modules/pkg"), "old\n");
    write(&fixture.main.join("lock"), "v2\n");
    write(&fixture.wt.join("lock"), "v2\n");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), "installed\n");
}

#[test]
fn a_main_checkout_without_the_folder_installs() {
    let fixture = Fixture::new("deps-bare-main");
    fs::remove_dir_all(fixture.main.join("node_modules")).expect("remove the folder");
    fixture.green(&fixture.wt);
    assert_eq!(pkg(&fixture.wt), "installed\n");
}

#[test]
fn unset_keys_do_nothing() {
    let fixture = Fixture::new("deps-unset");
    write(
        &fixture.main.join(".claude/project.env"),
        "DEPS_DIRS=node_modules\nINSTALL_CMD='touch installed'\n",
    );
    fixture.green(&fixture.wt);
    assert!(!fixture.wt.join("installed").exists());
    assert!(!fixture.wt.join("node_modules").exists());
}

fn with_dirs(fixture: &Fixture, dirs: &str) -> Output {
    let text = profile().replace("DEPS_DIRS=node_modules", &format!("DEPS_DIRS={dirs}"));
    write(&fixture.main.join(".claude/project.env"), &text);
    fixture.ensure(&fixture.wt)
}

#[test]
fn refuses_a_folder_it_could_not_safely_replace() {
    let fixture = Fixture::new("deps-unsafe");
    for dirs in ["../x", "/tmp/x", "."] {
        refused(&with_dirs(&fixture, dirs), "DEPS_DIRS");
    }
    refused(&with_dirs(&fixture, ".claude"), "DEPS_DIRS");
    refused(&with_dirs(&fixture, "unignored"), "DEPS_DIRS");

    let outside = fixture.tmp.path().join("outside");
    write(&outside.join("node_modules/keep"), "keep\n");
    symlink(&outside, fixture.wt.join("linked")).expect("link a parent");
    refused(&with_dirs(&fixture, "linked/node_modules"), "DEPS_DIRS");
    symlink(
        outside.join("node_modules"),
        fixture.wt.join("node_modules"),
    )
    .expect("link");
    refused(&with_dirs(&fixture, "node_modules"), "DEPS_DIRS");

    assert!(outside.join("node_modules/keep").is_file());
    assert_eq!(fixture.log(), "");
}

#[test]
fn refuses_folders_that_repeat_or_hold_one_another() {
    let fixture = Fixture::new("deps-nested");
    for dirs in [
        "'node_modules node_modules/'",
        "'node_modules node_modules/.vite'",
        "'node_modules/.vite node_modules'",
    ] {
        refused(&with_dirs(&fixture, dirs), "repeats");
    }
    assert_eq!(fixture.log(), "");
}

#[test]
fn the_install_runs_without_the_git_hooks_variables() {
    let fixture = Fixture::new("deps-env");
    let root = fixture.tmp.path().canonicalize().expect("the scratch dir");
    let mut command = hook("ensure-deps");
    command
        .current_dir(&fixture.main)
        .env("LOG", root.join("log"))
        .env("AGENT_WORK", root.join("work"))
        .env("GIT_INDEX_FILE", fixture.main.join(".git/index"));
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "install clean\n");
}

#[test]
fn verify_ensures_dependencies_before_it_lints() {
    let fixture = Fixture::new("deps-verify");
    write(&fixture.main.join("a.ts"), "let a\n");
    git(&fixture.main, &["add", "a.ts"]);
    git(&fixture.main, &["commit", "-qm", "a"]);
    let out = fixture.call(&fixture.main, &["verify"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "install clean\nlint\n");
}

#[test]
fn verify_names_an_install_that_changed_the_tree() {
    let fixture = Fixture::new("deps-dirtied");
    let text = profile().replace(INSTALL, "echo v2 >lock");
    write(&fixture.main.join(".claude/project.env"), &text);
    git(&fixture.main, &["commit", "-qam", "profile"]);
    refused(&fixture.call(&fixture.main, &["verify"]), "INSTALL_CMD");
}

#[test]
fn pre_commit_ensures_dependencies_only_when_it_lints() {
    let fixture = Fixture::new("deps-pre-commit");
    write(&fixture.main.join("d.md"), "d\n");
    git(&fixture.main, &["add", "d.md"]);
    let out = fixture.call(&fixture.main, &["pre-commit"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "");

    write(&fixture.main.join("a.ts"), "let a\n");
    git(&fixture.main, &["add", "a.ts"]);
    let out = fixture.call(&fixture.main, &["pre-commit"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "install clean\nlint\n");
}

#[test]
fn pre_commit_skips_lint_for_a_commit_of_dependency_files_alone() {
    let fixture = Fixture::new("deps-declared");
    let json = profile()
        .replace("SOURCE_EXTENSIONS=ts", "SOURCE_EXTENSIONS='ts json env'")
        .replace(
            "DEPS_LOCKFILES=lock",
            "DEPS_LOCKFILES='lock deps.json ./dots.json'",
        );
    write(&fixture.main.join(".claude/project.env"), &json);
    write(&fixture.wt.join("deps.json"), "{}\n");
    write(&fixture.wt.join("dots.json"), "{}\n");
    write(&fixture.wt.join("packages/a/package.json"), "{}\n");
    git(&fixture.wt, &["add", "-A"]);
    let out = fixture.call(&fixture.wt, &["pre-commit"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.contains("lint is skipped"), "{}", out.text());
    assert_eq!(fixture.log(), "");

    write(&fixture.wt.join("a.ts"), "let a\n");
    git(&fixture.wt, &["add", "a.ts"]);
    let out = fixture.call(&fixture.wt, &["pre-commit"]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(fixture.log(), "");
}

#[test]
fn the_stop_hook_clones_before_it_lints() {
    let fixture = Fixture::new("deps-stop-clone");
    write(&fixture.wt.join("a.ts"), "let a\n");
    let out = fixture.call(&fixture.wt, &["quality-checks"]);
    if clones(fixture.tmp.path()) {
        assert_eq!(out.code, 0, "{}", out.text());
        assert_eq!(pkg(&fixture.wt), "main\n");
        assert_eq!(fixture.log(), "lint\n");
    } else {
        refused(&out, "ensure-deps");
        assert_eq!(fixture.log(), "");
    }
}

#[test]
fn the_stop_hook_never_installs_and_skips_lint_instead() {
    let fixture = Fixture::new("deps-stop-install");
    write(&fixture.main.join("a.ts"), "let a\n");
    refused(
        &fixture.call(&fixture.main, &["quality-checks"]),
        "ensure-deps",
    );
    assert_eq!(fixture.log(), "");
}

#[test]
fn the_stop_hook_never_installs_a_differing_worktree() {
    let fixture = Fixture::new("deps-stop-differs");
    write(&fixture.wt.join("a.ts"), "let a\n");
    commit_lock(&fixture.wt, "v2\n");
    refused(
        &fixture.call(&fixture.wt, &["quality-checks"]),
        "differ from the main checkout's",
    );
    assert_eq!(fixture.log(), "");
    assert_eq!(pkg(&fixture.wt), "");
}

#[test]
fn pre_commit_warns_while_a_merge_or_a_cherry_pick_is_under_way() {
    for stopped in ["merge", "cherry-pick"] {
        let fixture = Fixture::new(&format!("deps-{stopped}"));
        for (dir, text) in [(&fixture.main, "let a\n"), (&fixture.wt, "let b\n")] {
            write(&dir.join("a.ts"), text);
            git(dir, &["add", "a.ts"]);
            git(dir, &["commit", "-qm", "a"]);
        }
        commit_lock(&fixture.wt, "v2\n");
        let out = common::spawning(|| git_command(&fixture.wt).args([stopped, "main"]).output())
            .expect("run git");
        assert!(!out.status.success(), "{stopped} must conflict");
        write(&fixture.wt.join("a.ts"), "let c\n");
        git(&fixture.wt, &["add", "a.ts"]);
        let out = fixture.call(&fixture.wt, &["pre-commit"]);
        assert_eq!(out.code, 0, "{stopped}: {}", out.text());
        assert!(
            out.stdout.contains("WARNING: Dependencies"),
            "{stopped}: {}",
            out.text()
        );
        assert_eq!(fixture.log(), "lint\n");
    }
}

#[test]
fn pre_commit_runs_the_command_of_the_main_checkout_not_the_worktrees() {
    let fixture = Fixture::new("deps-main-profile");
    let own = profile().replace("stub lint", "stub planted");
    write(&fixture.wt.join(".claude/project.env"), &own);
    write(&fixture.wt.join("a.ts"), "let a\n");
    git(&fixture.wt, &["add", "a.ts"]);
    let out = fixture.call(&fixture.wt, &["pre-commit"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!fixture.log().contains("planted"), "{}", fixture.log());
    assert!(fixture.log().contains("lint"), "{}", fixture.log());
}

#[test]
fn a_command_key_the_profile_leaves_out_ignores_the_environment() {
    let fixture = Fixture::new("deps-no-env");
    write(
        &fixture.main.join(".claude/project.env"),
        "SOURCE_EXTENSIONS=ts\n",
    );
    write(&fixture.main.join("a.ts"), "let a\n");
    git(&fixture.main, &["add", "a.ts"]);
    let mut command = fixture.command(&fixture.main, &["pre-commit"]);
    command.env("LINT_CMD", "stub planted");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.log(), "");
}

#[test]
fn a_branch_changing_the_install_command_and_lockfile_stamps_what_the_gates_read() {
    let fixture = Fixture::new("deps-split-profile");
    let own = profile().replace("echo installed", "echo planted");
    write(&fixture.wt.join(".claude/project.env"), &own);
    let read = commit_lock(&fixture.wt, "v2\n");
    let out = fixture.call(&fixture.wt, &["ensure-deps", "--install", &read]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(pkg(&fixture.wt), "installed\n");
    fixture.clear_log();
    for command in ["ensure-deps", "pre-commit"] {
        write(&fixture.wt.join("a.ts"), "let a\n");
        git(&fixture.wt, &["add", "a.ts"]);
        let out = fixture.call(&fixture.wt, &[command]);
        assert_eq!(out.code, 0, "{command}: {}", out.text());
        assert!(!fixture.log().contains("install"), "{}", fixture.log());
    }
}

#[test]
fn a_repository_whose_git_directory_is_elsewhere_reads_its_own_profile() {
    let tmp = TempDir::new("deps-separate-git-dir");
    let root = tmp.path().canonicalize().expect("resolve the scratch dir");
    executable(&root.join("bin/stub"), STUB);
    let repo = root.join("repo");
    git(
        &root,
        &[
            "init",
            "-q",
            "-b",
            "main",
            "--separate-git-dir",
            "gitdir",
            "repo",
        ],
    );
    write(
        &repo.join(".claude/project.env"),
        "SOURCE_EXTENSIONS=ts\nLINT_CMD='stub lint'\n",
    );
    write(&repo.join("a.ts"), "let a\n");
    git(&repo, &["add", "-A"]);
    let mut command = hook("pre-commit");
    command
        .current_dir(&repo)
        .env("PATH", path_with(&[&root.join("bin")]))
        .env("LOG", root.join("log"))
        .env("AGENT_WORK", root.join("work"));
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let log = fs::read_to_string(root.join("log")).unwrap_or_default();
    assert_eq!(log, "lint\n");
}

#[test]
fn a_worktree_of_a_bare_clone_named_dot_git_reads_its_own_profile() {
    reads_its_own_profile_beside(true);
}

#[test]
fn a_worktree_of_a_git_dir_with_core_worktree_elsewhere_reads_its_own_profile() {
    reads_its_own_profile_beside(false);
}

fn reads_its_own_profile_beside(bare: bool) {
    let tmp = TempDir::new(if bare {
        "deps-bare-dot-git"
    } else {
        "deps-core-worktree"
    });
    let root = tmp.path().canonicalize().expect("resolve the scratch dir");
    executable(&root.join("bin/stub"), STUB);
    git(&root, &["init", "-q", "-b", "main", "origin"]);
    git(
        &root.join("origin"),
        &["commit", "--allow-empty", "-qm", "a"],
    );
    if bare {
        git(&root, &["clone", "-q", "--bare", "origin", "proj/.git"]);
    } else {
        git(&root, &["clone", "-q", "origin", "proj"]);
        let elsewhere = root.join("origin").display().to_string();
        git(&root.join("proj"), &["config", "core.worktree", &elsewhere]);
    }
    git(
        &root.join("proj/.git"),
        &["worktree", "add", "-q", "-b", "x", "../wt"],
    );
    let wt = root.join("proj/wt");
    write(
        &wt.join(".claude/project.env"),
        "SOURCE_EXTENSIONS=ts\nLINT_CMD='stub lint'\n",
    );
    write(&root.join("proj/.claude/project.env"), "LINT_CMD=false\n");
    write(&wt.join("a.ts"), "let a\n");
    git(&wt, &["add", "-A"]);
    let mut command = hook("pre-commit");
    command
        .current_dir(&wt)
        .env("PATH", path_with(&[&root.join("bin")]))
        .env("LOG", root.join("log"))
        .env("AGENT_WORK", root.join("work"));
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let log = fs::read_to_string(root.join("log")).unwrap_or_default();
    assert_eq!(log, "lint\n");
}
