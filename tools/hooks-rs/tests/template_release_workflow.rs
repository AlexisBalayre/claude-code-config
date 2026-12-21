mod common;
use common::{git, isolated, run, write, Output, TempDir};
use std::path::{Path, PathBuf};

/// The script of the `Check` step, as the runner gets it.
fn script() -> String {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/template-release.yml");
    let workflow = std::fs::read_to_string(path).expect("read the Template release workflow");
    let script: Vec<_> = workflow
        .lines()
        .skip_while(|line| line.trim() != "- name: Check")
        .skip_while(|line| line.trim() != "run: |")
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with("          "))
        .collect();
    assert!(!script.is_empty(), "no script in the Check step");
    script.join("\n")
}

fn change(repo: &Path, path: &str, subject: &str) {
    write(&repo.join(path), subject);
    git(repo, &["add", path]);
    git(repo, &["commit", "-q", "-m", subject]);
}

/// A repository whose binary is released, with the built binary where the step runs it.
fn released(name: &str) -> (TempDir, PathBuf) {
    let tmp = TempDir::new(name);
    let repo = tmp.path().join("repo");
    git(tmp.path(), &["init", "-q", "-b", "main", "repo"]);
    change(&repo, "tools/hooks-rs/a.rs", "feat: a binary");
    git(&repo, &["tag", "v1.0.0"]);
    let built = repo.join("tools/hooks-rs/target/debug");
    std::fs::create_dir_all(&built).expect("create the target folder");
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_claude-hooks"),
        built.join("claude-hooks"),
    )
    .expect("link the binary");
    (tmp, repo)
}

fn check(repo: &Path, git_ref: &str, version: &str) -> Output {
    run(
        isolated("bash")
            .args(["-e", "-c", &script()])
            .current_dir(repo)
            .env("GITHUB_REF", git_ref)
            .env("VERSION", version),
        "",
    )
}

#[test]
fn a_trunk_with_its_binary_released_can_be_tagged() {
    let (_tmp, repo) = released("template-release-ok");
    change(&repo, "docs/a.md", "feat: a page");

    let out = check(&repo, "refs/heads/main", "template-v1.2.3");

    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn an_unreleased_binary_change_is_refused() {
    let (_tmp, repo) = released("template-release-unreleased");
    change(&repo, "tools/hooks-rs/a.rs", "fix: the binary");

    let out = check(&repo, "refs/heads/main", "template-v1.2.3");

    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("v1.0.1"), "{}", out.text());
}

#[test]
fn a_crate_change_next_version_does_not_count_is_refused() {
    let (_tmp, repo) = released("template-release-refactor");
    change(&repo, "tools/hooks-rs/src/a.rs", "refactor: the binary");
    // A template release on HEAD is not the binary's last one.
    git(&repo, &["tag", "template-v1.2.2"]);

    let out = check(&repo, "refs/heads/main", "template-v1.2.3");

    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("since v1.0.0"), "{}", out.text());
}

#[test]
fn a_repository_with_no_release_tag_is_refused() {
    let (_tmp, repo) = released("template-release-untagged");
    git(&repo, &["tag", "-d", "v1.0.0"]);
    // A commit next-version counts no release for, so the step reaches its own look for the tag.
    git(&repo, &["commit", "--amend", "-q", "-m", "docs: a binary"]);

    let out = check(&repo, "refs/heads/main", "template-v1.2.3");

    assert_ne!(out.code, 0, "{}", out.text());
    assert!(out.stderr.contains("No names found"), "{}", out.text());
}

#[test]
fn a_next_version_error_stops_the_tag() {
    let (_tmp, repo) = released("template-release-error");
    // next-version stops on a release tag it cannot read, unless that tag is on HEAD.
    change(&repo, "docs/a.md", "docs: a page");
    git(&repo, &["tag", "v1.0.1-rc.1"]);
    change(&repo, "docs/b.md", "docs: another page");

    let out = check(&repo, "refs/heads/main", "template-v1.2.3");

    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("is not vX.Y.Z"), "{}", out.text());
}

#[test]
fn another_branch_or_another_tag_shape_is_refused() {
    let (_tmp, repo) = released("template-release-shape");
    let main = "refs/heads/main";
    for (git_ref, version) in [
        ("refs/heads/topic", "template-v1.2.3"),
        (main, ""),
        (main, "v1.2.3"),
        (main, "template-v1.2"),
        (main, "template-v1.2.3-rc1"),
        (main, "x/template-v1.2.3"),
    ] {
        let out = check(&repo, git_ref, version);
        assert_eq!(out.code, 1, "{git_ref} '{version}': {}", out.text());
    }
}
