mod common;
use common::{
    executable, git, git_stdout, is_the_template, isolated, path_with, run, write, Output, TempDir,
};
use std::path::{Path, PathBuf};

// A copy syncs these tests but keeps scripts/ under vendor/, or stale at its root.

const KEPT: [&str; 3] = ["AGENTS.md", "docs/conventions/core.md", "docs/glossary.md"];

fn commit(repo: &Path, message: &str) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", message]);
}

/// An upstream, and a private copy of it that has its own `origin` and an `upstream` remote.
fn copy(name: &str) -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new(name);
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main", "upstream"]);
    let upstream = root.join("upstream");
    for path in KEPT.iter().chain(&["other.txt"]) {
        write(&upstream.join(path), "one\n");
    }
    commit(&upstream, "docs: one");
    git(root, &["clone", "-q", "--bare", "upstream", "origin.git"]);
    git(root, &["clone", "-q", "origin.git", "copy"]);
    let copy = root.join("copy");
    git(&copy, &["remote", "add", "upstream", "../upstream"]);
    // The script's last step opens a pull request.
    executable(&root.join("bin/gh"), "#!/bin/sh\n");
    (tmp, upstream, copy)
}

fn sync(tmp: &TempDir, copy: &Path) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/upstream-sync.sh");
    run(
        isolated("bash")
            .arg(script)
            .current_dir(copy)
            .env("PATH", path_with(&[&tmp.path().join("bin")]))
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t"),
        "",
    )
}

/// The copy edits one file, deletes another and leaves the third as it was; upstream changes all
/// three.
fn diverge(upstream: &Path, copy: &Path) {
    write(&copy.join("AGENTS.md"), "mine\n");
    std::fs::remove_file(copy.join("docs/glossary.md")).expect("delete the glossary");
    commit(copy, "docs: mine");
    git(copy, &["push", "-q", "origin", "main"]);
    for path in KEPT {
        write(&upstream.join(path), "upstream's own\n");
    }
    write(&upstream.join("other.txt"), "two\n");
    commit(upstream, "docs: two");
}

fn assert_kept(copy: &Path) {
    let read = |path: &str| std::fs::read_to_string(copy.join(path)).ok();
    assert_eq!(read("AGENTS.md").as_deref(), Some("mine\n"));
    assert_eq!(read("docs/conventions/core.md").as_deref(), Some("one\n"));
    assert_eq!(read("docs/glossary.md"), None);
}

#[test]
fn a_copy_keeps_its_own_docs_and_takes_the_rest() {
    if !is_the_template() {
        return;
    }
    let (tmp, upstream, copy) = copy("upstream-sync-keep");
    diverge(&upstream, &copy);

    let out = sync(&tmp, &copy);

    assert_eq!(out.code, 0, "{}", out.text());
    assert_kept(&copy);
    assert_eq!(git_stdout(&copy, &["show", "HEAD:other.txt"]), "two");
    assert_eq!(git_stdout(&copy, &["status", "--porcelain"]), "");
    let parents = git_stdout(&copy, &["rev-parse", "HEAD^@"]);
    assert_eq!(parents.lines().count(), 2, "{}", out.text());
}

#[test]
fn a_doc_upstream_adds_is_not_added_to_the_copy() {
    if !is_the_template() {
        return;
    }
    let (tmp, upstream, copy) = copy("upstream-sync-added");
    let added = "docs/explanation/security-model.md";
    write(&upstream.join(added), "upstream's own\n");
    diverge(&upstream, &copy);

    let out = sync(&tmp, &copy);

    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!copy.join(added).exists());
    assert_eq!(git_stdout(&copy, &["status", "--porcelain"]), "");
}

#[test]
fn a_merge_git_refuses_to_start_is_reported_as_such() {
    if !is_the_template() {
        return;
    }
    let (tmp, upstream, copy) = copy("upstream-sync-refused");
    git(&copy, &["config", "status.showUntrackedFiles", "no"]);
    write(&copy.join("new.txt"), "untracked\n");
    write(&upstream.join("new.txt"), "upstream\n");
    commit(&upstream, "docs: two");

    let out = sync(&tmp, &copy);

    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr.contains("git merge did not start"),
        "{}",
        out.text()
    );
}

#[test]
fn a_conflict_elsewhere_stops_with_the_docs_already_kept() {
    if !is_the_template() {
        return;
    }
    let (tmp, upstream, copy) = copy("upstream-sync-conflict");
    write(&copy.join("other.txt"), "my two\n");
    diverge(&upstream, &copy);

    let out = sync(&tmp, &copy);

    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr.contains("resolve the conflicts"),
        "{}",
        out.text()
    );
    assert_kept(&copy);
    assert_eq!(
        git_stdout(&copy, &["diff", "--name-only", "--diff-filter=U"]),
        "other.txt"
    );
}
