mod common;

use common::{git, git_stdout, hook, run, write, Output, TempDir};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");
const ENV: &str = "SOURCE_EXTENSIONS=\"ts\"\nLINT_CMD=\"stub lint\"\nTYPECHECK_CMD=\"stub typecheck\"\nTEST_CMD=\"stub test\"\n";
const STUB: &str = "#!/bin/bash
echo \"$1\" >>\"$STUB_CALLS\"
[ \"$1\" = lint ] && echo \"$*\" >>\"$STUB_CALLS.lint\"
[ \"$1\" = \"${STUB_TOUCH:-}\" ] && : >touched
[ \"$1\" = \"${STUB_COMMIT:-}\" ] && git commit -q --allow-empty -m mid-run
[ \"$1\" != \"${STUB_FAIL:-}\" ] && [ \"$1 ${2:-}\" != \"${STUB_FAIL:-}\" ]
";
// Stands in for the real cargo, so a crate gate costs no build, and logs whether it ran locked.
const CARGO: &str = "#!/bin/bash
echo \"${GATE_LOCK_HELD:+locked }$(basename \"$PWD\"): cargo $*\" >>\"$STUB_CALLS\"
[ \"cargo $1\" != \"${STUB_FAIL:-}\" ]
";

struct Repo(TempDir);

impl Repo {
    fn new(test: &str) -> Repo {
        Repo::with_env(test, ENV)
    }

    fn with_env(test: &str, env: &str) -> Repo {
        let repo = Repo(TempDir::new(test));
        git(repo.0.path(), &["init", "-q", "-b", "feature/x", "r"]);
        let stub = repo.0.path().join("bin/stub");
        write(&stub, STUB);
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).expect("chmod the stub");
        let cargo = repo.0.path().join("bin/cargo");
        write(&cargo, CARGO);
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).expect("chmod cargo");
        repo.commit(&[(".claude/project.env", env), ("a.ts", "let a\n")]);
        repo
    }

    fn dir(&self) -> PathBuf {
        self.0.path().join("r")
    }

    fn commit(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            write(&self.dir().join(path), text);
        }
        git(&self.dir(), &["add", "-A"]);
        git(&self.dir(), &["commit", "-qm", "next"]);
    }

    /// The environment of a verify run: the stub first on PATH, and an identity for the stub's
    /// own commit.
    fn env<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        let path = std::env::var("PATH").unwrap_or_default();
        command
            .current_dir(self.dir())
            .env(
                "PATH",
                format!("{}:{path}", self.0.path().join("bin").display()),
            )
            .env("STUB_CALLS", self.0.path().join("calls"))
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
    }

    fn verify(&self, stub: &[(&str, &str)]) -> Output {
        let mut command = hook("verify");
        run(self.env(&mut command).envs(stub.iter().copied()), "")
    }

    /// What the stub logged, in order.
    fn calls(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.0.path().join("calls")).unwrap_or_default();
        calls.lines().map(String::from).collect()
    }

    /// The command line of each lint run, in order.
    fn linted(&self) -> Vec<String> {
        let runs = fs::read_to_string(self.0.path().join("calls.lint")).unwrap_or_default();
        runs.lines().map(String::from).collect()
    }

    fn stamp(&self) -> String {
        fs::read_to_string(self.dir().join(".git/verify-stamp")).unwrap_or_default()
    }
}

fn last_line(out: &Output) -> &str {
    out.stderr.lines().last().unwrap_or_default()
}

#[test]
fn stamps_a_clean_green_tree() {
    let repo = Repo::new("green");
    let out = repo.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(repo.calls(), ["lint", "typecheck", "test"]);
    let tree = Command::new("git")
        .args(["rev-parse", "HEAD^{tree}"])
        .current_dir(repo.dir())
        .output()
        .expect("run git");
    let tree = String::from_utf8_lossy(&tree.stdout).trim_end().to_owned();
    assert!(
        repo.stamp().starts_with(&format!("{tree} ")),
        "{}",
        repo.stamp()
    );
    assert!(
        out.stdout.contains(&format!("verify: tree {tree} of ")),
        "{}",
        out.stdout
    );
    assert!(out.stdout.ends_with(" is green.\n"), "{}", out.stdout);
}

#[test]
fn refuses_a_dirty_tree_before_any_gate() {
    let repo = Repo::new("dirty");
    write(&repo.dir().join("new.txt"), "new\n");
    let out = repo.verify(&[]);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr
            .starts_with("verify: commit or drop your changes first"),
        "{}",
        out.stderr
    );
    assert!(repo.calls().is_empty(), "{:?}", repo.calls());
    assert_eq!(repo.stamp(), "");

    git(&repo.dir(), &["config", "status.showUntrackedFiles", "no"]);
    assert_eq!(
        repo.verify(&[]).code,
        1,
        "an untracked file hidden by the config"
    );
    assert_eq!(repo.stamp(), "");
}

#[test]
fn names_a_red_suite_and_stops_there() {
    let repo = Repo::new("red-typecheck");
    let out = repo.verify(&[("STUB_FAIL", "typecheck")]);
    assert_eq!(out.code, 1);
    assert_eq!(last_line(&out), "verify: red: stub typecheck");
    assert!(
        !repo.calls().contains(&"test".to_owned()),
        "{:?}",
        repo.calls()
    );
    assert_eq!(repo.stamp(), "");

    let repo = Repo::new("red-test");
    let out = repo.verify(&[("STUB_FAIL", "test")]);
    assert_eq!(out.code, 1);
    assert_eq!(last_line(&out), "verify: red: stub test");
    assert_eq!(repo.stamp(), "");
}

#[test]
fn names_a_red_lint_and_runs_no_suite() {
    let repo = Repo::new("red-lint");
    let out = repo.verify(&[("STUB_FAIL", "lint")]);
    assert_ne!(out.code, 0);
    assert_eq!(last_line(&out), "verify: red: lint");
    assert!(
        !repo.calls().contains(&"typecheck".to_owned()),
        "{:?}",
        repo.calls()
    );
    assert_eq!(repo.stamp(), "");
}

#[test]
fn stays_red_on_a_red_lint_whose_report_cannot_be_printed() {
    let repo = Repo::new("closed-stderr");
    let mut shell = Command::new("sh");
    shell.args([
        "-c",
        "exec \"$@\" 2>&-",
        "_",
        env!("CARGO_BIN_EXE_claude-hooks"),
        "verify",
    ]);
    shell
        .env_clear()
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let out = run(repo.env(&mut shell).env("STUB_FAIL", "lint"), "");
    assert_ne!(out.code, 0);
    assert_eq!(repo.stamp(), "");
    assert!(
        !repo.calls().contains(&"typecheck".to_owned()),
        "{:?}",
        repo.calls()
    );
}

#[test]
fn names_a_red_check_agent_config() {
    let repo = Repo::new("red-check");
    repo.commit(&[("broken.sh", "if true; then\n")]);
    let out = repo.verify(&[]);
    assert_ne!(out.code, 0);
    assert_eq!(last_line(&out), "verify: red: check-agent-config");
    assert!(
        !repo.calls().contains(&"typecheck".to_owned()),
        "{:?}",
        repo.calls()
    );
    assert_eq!(repo.stamp(), "");
}

#[test]
fn refuses_a_tree_that_changed_during_the_run() {
    let repo = Repo::new("touched");
    let out = repo.verify(&[("STUB_TOUCH", "test")]);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr
            .contains("verify: HEAD or the tree changed during the run"),
        "{}",
        out.stderr
    );
    assert_eq!(repo.stamp(), "");
}

#[test]
fn refuses_a_head_that_moved_during_the_run() {
    let repo = Repo::new("moved");
    let out = repo.verify(&[("STUB_COMMIT", "test")]);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr
            .contains("verify: HEAD or the tree changed during the run"),
        "{}",
        out.stderr
    );
    assert_eq!(repo.stamp(), "");
}

// A local branch named origin/main sits on the commit before a.ts: taken as the base, it would
// make a.ts a changed source and run the lint.
#[test]
fn diffs_from_the_remote_trunk_and_lints_only_changed_sources() {
    let repo = Repo::new("base");
    repo.commit(&[("b.ts", "let b\n")]);
    git(
        &repo.dir(),
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    git(&repo.dir(), &["branch", "origin/main", "HEAD^"]);
    repo.commit(&[("docs/a.md", "text\n")]);
    let out = repo.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(repo.calls(), ["typecheck", "test"]);
}

#[test]
fn runs_the_crate_gates_under_the_lock_before_the_suites_when_the_range_touches_the_crate() {
    let repo = Repo::new("crate");
    repo.commit(&[
        ("tools/hooks-rs/Cargo.toml", "[package]\n"),
        ("tools/hooks-rs/src/a.rs", "fn a() {}\n"),
    ]);
    let out = repo.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        repo.calls()[1..],
        [
            "locked hooks-rs: cargo fmt --check",
            "locked hooks-rs: cargo clippy --release --locked --all-targets -- -D warnings",
            "locked hooks-rs: cargo test --release --locked",
            "typecheck",
            "test"
        ]
    );
}

/// Assert that a change to `path` alone runs the crate's gates, in verify and in the Hooks
/// workflow.
fn assert_crate_input(test: &str, path: &str) {
    // Tests run at once and may share a path, and a scratch directory is named by this alone.
    let repo = Repo::new(&format!("{test}-{}", path.replace('/', "-")));
    repo.commit(&[("tools/hooks-rs/Cargo.toml", "[package]\n")]);
    git(
        &repo.dir(),
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    repo.commit(&[(path, "echo changed\n")]);
    let out = repo.verify(&[]);
    assert_eq!(out.code, 0, "{path}: {}", out.stderr);
    assert!(
        repo.calls()
            .contains(&"locked hooks-rs: cargo test --release --locked".to_owned()),
        "verify runs no crate gate for {path}: {:?}",
        repo.calls()
    );

    let workflow = Path::new(CRATE).join("../../.github/workflows/hooks-rs.yml");
    let workflow = fs::read_to_string(workflow).expect("read the Hooks workflow");
    let listed = workflow
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "paths:")
        .skip(1)
        .map_while(|line| line.strip_prefix("- "))
        .any(|entry| match entry.strip_suffix("**") {
            Some(dir) => path.starts_with(dir),
            None => path == entry,
        });
    assert!(listed, "the Hooks workflow's paths miss {path}");
}

// The crate's tests run setup.sh, read the settings, the shipped list, the move-to-the-plugins
// page, the adopter guide and the Hooks and review workflows as they run, and compile in files of
// .claude/worker/, so a change to one of these alone can turn them red.
#[test]
fn runs_the_crate_gates_when_the_range_touches_one_file_the_crate_tests_read() {
    for path in [
        "setup.sh",
        "plugins/guards/PIN",
        ".claude-plugin/shipped.txt",
        "docs/how-to/move-to-the-plugins.md",
        ".claude/settings.json",
        ".claude/worker/workers.tmux.conf",
        ".github/workflows/hooks-rs.yml",
        ".github/workflows/claude-code-review.yml",
        "docs/how-to/adopt-the-plugins.md",
    ] {
        assert_crate_input("listed", path);
    }
}

/// Add to `found` the repository path of each file that a source under `dir`, itself a path from
/// the repository root, includes as text from outside the crate.
fn included_from_outside(dir: &Path, found: &mut BTreeSet<String>) {
    // In two pieces, so this file's own source holds no match.
    let needle = concat!("include_", "str!(");
    let root = Path::new(CRATE).join("../..");
    for entry in fs::read_dir(root.join(dir)).expect("list the sources") {
        let entry = entry.expect("a source entry");
        let path = dir.join(entry.file_name());
        if entry.file_type().expect("a file type").is_dir() {
            included_from_outside(&path, found);
            continue;
        }
        let source = fs::read_to_string(root.join(&path)).expect("read a source");
        for call in source.split(needle).skip(1) {
            let (literal, _) = call
                .trim_start()
                .strip_prefix('"')
                .and_then(|rest| rest.split_once('"'))
                .unwrap_or_else(|| panic!("{}: include a literal path", path.display()));
            let mut target = PathBuf::new();
            for part in dir.join(literal).components() {
                match part {
                    Component::ParentDir => {
                        assert!(target.pop(), "{literal} leaves the repository")
                    }
                    other => target.push(other),
                }
            }
            if !target.starts_with("tools/hooks-rs") {
                found.insert(target.to_str().expect("a UTF-8 path").to_owned());
            }
        }
    }
}

#[test]
fn every_file_the_crate_includes_from_outside_it_runs_its_gates() {
    let mut found = BTreeSet::new();
    for dir in ["tools/hooks-rs/src", "tools/hooks-rs/tests"] {
        included_from_outside(Path::new(dir), &mut found);
    }
    for known in [
        ".claude/worker/worker-prompt.md",
        ".claude/worker/worker-settings.json",
        ".claude/worker/workers.tmux.conf",
    ] {
        assert!(
            found.contains(known),
            "the scan misses a known include {known}: {found:?}"
        );
    }
    for path in &found {
        assert_crate_input("included", path);
    }
}

#[test]
fn runs_no_crate_gate_when_the_range_leaves_the_crate_alone() {
    let repo = Repo::new("crate-untouched");
    repo.commit(&[
        ("tools/hooks-rs/Cargo.toml", "[package]\n"),
        ("tools/hooks-rs/src/a.rs", "fn a() {}\n"),
    ]);
    git(
        &repo.dir(),
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    // Neighbours of the paths that do run them.
    repo.commit(&[
        ("docs/a.md", "text\n"),
        (".claude/settings.json.orig", "{}\n"),
        (".claude/worker.md", "text\n"),
        (".github/workflows/other.yml", "on: push\n"),
    ]);
    let out = repo.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(repo.calls(), ["typecheck", "test"]);
}

/// A repo whose crate commit is stamped green, then one more commit of `files`, verified again:
/// the stub's calls of that second run.
fn second_run(test: &str, files: &[(&str, &str)]) -> (Repo, Output, Vec<String>) {
    let repo = Repo::new(test);
    repo.commit(&[
        ("tools/hooks-rs/Cargo.toml", "[package]\n"),
        ("tools/hooks-rs/src/a.rs", "fn a() {}\n"),
    ]);
    let first = repo.verify(&[]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let _ = fs::remove_file(repo.0.path().join("calls"));
    repo.commit(files);
    let out = repo.verify(&[]);
    let calls = repo.calls();
    (repo, out, calls)
}

#[test]
fn stamps_a_doc_only_commit_on_a_stamped_head_without_the_crate_gates() {
    let (repo, out, calls) = second_run("docs-on-stamp", &[("docs/a.md", "text\n")]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    // Lint runs on the sources of a range with no trunk to diff from; the crate gates do not.
    assert_eq!(calls, ["lint", "typecheck", "test"]);
    assert!(
        out.stdout
            .contains("crate gates skipped: only docs changed since green tree"),
        "{}",
        out.stdout
    );
    assert_eq!(repo.stamp().lines().count(), 2);
}

#[test]
fn runs_the_crate_gates_on_a_stamped_head_when_the_next_commit_is_not_docs_only() {
    for path in [
        "src/b.rs",
        "tools/hooks-rs/NOTES.md",
        ".claude/worker/NOTES.md",
        "docs/a.md.rs",
    ] {
        let (_repo, out, calls) = second_run(
            &format!("not-docs-{}", path.replace('/', "-")),
            &[(path, "x\n")],
        );
        assert_eq!(out.code, 0, "{path}: {}", out.stderr);
        assert!(
            calls.contains(&"locked hooks-rs: cargo test --release --locked".to_owned()),
            "{path}: {calls:?}"
        );
    }
}

#[test]
fn runs_the_crate_gates_when_the_stamp_cannot_be_trusted() {
    let repo = Repo::new("stamp-untrusted");
    repo.commit(&[("tools/hooks-rs/Cargo.toml", "[package]\n")]);
    let stamped = git_stdout(&repo.dir(), &["rev-parse", "HEAD"]);
    let stamped = stamped.trim();
    let stamps = repo.dir().join(".git/verify-stamp");
    let wrong_tree = "0".repeat(40);
    let docs = std::cell::Cell::new(0);
    let run = |repo: &Repo| {
        // Each run commits a different text, or the commit would be empty.
        docs.set(docs.get() + 1);
        repo.commit(&[("docs/a.md", &format!("text {}\n", docs.get()))]);
        let out = repo.verify(&[]);
        assert_eq!(out.code, 0, "{}", out.stderr);
        let ran = repo
            .calls()
            .contains(&"locked hooks-rs: cargo test --release --locked".to_owned());
        let _ = fs::remove_file(repo.0.path().join("calls"));
        ran
    };
    // A line whose tree is not its commit's.
    write(
        &stamps,
        &format!("{wrong_tree} 2026-01-01T00:00:00Z {stamped}\n"),
    );
    assert!(run(&repo), "a forged tree skips the gates");
    // A commit that is not an ancestor of the head, cut from the crate commit and differing from
    // the head by .md files alone, so only the ancestor check refuses the skip.
    git(&repo.dir(), &["checkout", "-q", "-b", "side", "HEAD~1"]);
    repo.commit(&[("side.md", "x\n")]);
    let side = git_stdout(&repo.dir(), &["rev-parse", "HEAD"]);
    let side_tree = git_stdout(&repo.dir(), &["rev-parse", "HEAD^{tree}"]);
    git(&repo.dir(), &["checkout", "-q", "feature/x"]);
    write(
        &stamps,
        &format!(
            "{} 2026-01-01T00:00:00Z {}\n",
            side_tree.trim(),
            side.trim()
        ),
    );
    assert!(run(&repo), "a stamp off the head's history skips the gates");
    // A stamps file that cannot be read.
    fs::remove_file(&stamps).expect("remove the stamps");
    // Not text, so it cannot be read, but the run can still append its own stamp.
    fs::write(&stamps, [0xff, 0xfe, b'\n']).expect("write the stamps");
    assert!(
        run(&repo),
        "an unreadable stamps file must still run the gates"
    );
}

#[test]
fn runs_no_crate_gate_when_the_range_deletes_the_crate() {
    let repo = Repo::new("crate-deleted");
    repo.commit(&[
        ("tools/hooks-rs/Cargo.toml", "[package]\n"),
        ("tools/hooks-rs/src/a.rs", "fn a() {}\n"),
    ]);
    git(
        &repo.dir(),
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    fs::remove_dir_all(repo.dir().join("tools/hooks-rs")).expect("drop the crate");
    // An earlier build's output outlives the deletion, since git ignores it.
    repo.commit(&[(".gitignore", "target/\n"), ("tools/hooks-rs/target/x", "")]);
    let out = repo.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(repo.calls(), ["typecheck", "test"]);
}

#[test]
fn names_a_red_crate_gate_and_stamps_nothing() {
    let repo = Repo::new("crate-red");
    repo.commit(&[
        ("tools/hooks-rs/Cargo.toml", "[package]\n"),
        ("tools/hooks-rs/src/a.rs", "fn a() {}\n"),
    ]);
    let out = repo.verify(&[("STUB_FAIL", "cargo clippy")]);
    assert_eq!(out.code, 1);
    assert_eq!(
        last_line(&out),
        "verify: red: cd tools/hooks-rs && cargo clippy --release --locked --all-targets -- -D warnings"
    );
    assert!(
        !repo.calls().iter().any(|call| call.contains("cargo test")),
        "{:?}",
        repo.calls()
    );
    assert_eq!(repo.stamp(), "");
}

#[test]
fn lints_the_changed_sources_that_still_exist() {
    let repo = Repo::new("lint-files");
    repo.commit(&[("gone.ts", "let g\n")]);
    git(
        &repo.dir(),
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    fs::remove_file(repo.dir().join("gone.ts")).expect("delete the source");
    repo.commit(&[("b.ts", "let b\n"), ("docs/a.md", "text\n")]);
    let out = repo.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(repo.linted(), ["lint b.ts"]);
}

/// A change of 5002 sources: one exec of every path would outgrow the argument limit. The
/// fixture's own a.ts is the first path of the first run.
fn large_change(test: &str) -> Repo {
    let repo = Repo::new(test);
    let names: Vec<String> = (0..5001).map(|n| format!("many/f{n:04}.ts")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "")).collect();
    repo.commit(&files);
    repo
}

#[test]
fn lints_a_large_change_in_several_runs() {
    let repo = large_change("lint-runs");
    let out = repo.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let runs = repo.linted();
    assert_eq!(runs.len(), 2);
    assert!(runs[0].ends_with(" many/f4998.ts"));
    assert_eq!(runs[1], "lint many/f4999.ts many/f5000.ts");
}

#[test]
fn fails_when_any_lint_run_fails() {
    let repo = large_change("lint-runs-red");
    let out = repo.verify(&[("STUB_FAIL", "lint a.ts")]);
    assert_eq!(out.code, 1);
    assert_eq!(last_line(&out), "verify: red: lint");
    assert_eq!(repo.linted().len(), 2);
}

#[test]
fn says_why_when_a_lint_run_cannot_start() {
    let repo = Repo::new("lint-no-tmp");
    let missing = repo.0.path().join("missing");
    let out = repo.verify(&[("TMPDIR", missing.to_str().expect("a UTF-8 temp path"))]);
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("xargs: sh: "), "{}", out.stderr);
    assert!(last_line(&out).contains("lint"), "{}", out.stderr);
}

#[test]
fn stamps_without_a_suite_when_none_is_configured() {
    let env =
        "SOURCE_EXTENSIONS=\"ts\"\nLINT_CMD=\"stub lint\"\nTYPECHECK_CMD=\"\"\nTEST_CMD=\"\"\n";
    let repo = Repo::with_env("no-suites", env);
    let out = repo.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(repo.calls(), ["lint"]);
    assert_ne!(repo.stamp(), "");
}

// Lint needs no machine to itself, so it runs while another run holds the lock; the suites wait
// for it.
#[test]
fn runs_lint_outside_the_lock_and_the_suites_under_it() {
    let repo = Repo::new("held");
    let mut holder = Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("spawn the holder");
    let lock = repo.dir().join(".git/gate-lock");
    write(&lock.join("pid"), &format!("{}\n", holder.id()));
    let mut command = hook("verify");
    let mut verify = repo
        .env(&mut command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn verify");
    let queued =
        || fs::read_dir(repo.dir().join(".git/gate-lock.queue")).is_ok_and(|d| d.count() > 0);
    for _ in 0..300 {
        if queued() {
            break;
        }
        sleep(Duration::from_millis(100));
    }
    let before = repo.calls();
    holder.kill().expect("kill the holder");
    holder.wait().expect("reap the holder");
    let status = verify.wait().expect("wait for verify");
    assert_eq!(before, ["lint"], "while the lock was held");
    assert!(status.success());
    assert_eq!(repo.calls()[1..], ["typecheck", "test"]);
    assert_ne!(repo.stamp(), "");
}
