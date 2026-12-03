mod common;
use common::{git, hook, run, Output, TempDir};
use std::path::Path;

/// A repo with one `feat` commit, `tag` on it when not empty, then one commit per message.
fn repo(name: &str, tag: &str, messages: &[&str]) -> TempDir {
    let repo = TempDir::new(name);
    git(repo.path(), &["init", "-q", "-b", "main"]);
    commit(repo.path(), "feat: before the tag");
    if !tag.is_empty() {
        git(repo.path(), &["tag", tag]);
    }
    for message in messages {
        commit(repo.path(), message);
    }
    repo
}

/// A commit that touches the crate, so it counts toward the version.
fn commit(repo: &Path, message: &str) {
    commit_in(repo, "tools/hooks-rs/note", message);
}

fn commit_in(repo: &Path, file: &str, message: &str) {
    let path = repo.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, message).unwrap();
    git(repo, &["add", file]);
    git(repo, &["commit", "-q", "-m", message]);
}

fn next_version(repo: &Path) -> Output {
    run(hook("next-version").current_dir(repo), "")
}

/// Assert the tag printed for `repo`; "" means no release.
fn expect(repo: &Path, want: &str, case: &str) {
    let out = next_version(repo);
    assert_eq!(out.code, 0, "{case}: {}", out.text());
    assert_eq!(out.stdout.trim_end(), want, "{case}");
}

#[test]
fn the_highest_bump_since_the_last_tag_decides_the_version() {
    #[rustfmt::skip]
    let cases: [(&str, &str, &str, &[&str]); 15] = [
        ("v1.1.1", "fix bumps the patch", "v1.1.0", &["fix(ci): pin the runner (#75)"]),
        ("v1.1.1", "perf bumps the patch", "v1.1.0", &["perf: skip the scan"]),
        ("v1.2.0", "feat bumps the minor and resets the patch", "v1.1.4", &["feat(review): add a panel (#76)"]),
        ("v1.2.0", "the highest bump in the range wins", "v1.1.0", &["feat: a", "fix: b", "docs: c"]),
        ("v1.2.0", "an older fix does not lower a newer feat", "v1.1.0", &["fix: a", "feat: b"]),
        ("v2.0.0", "an older feat does not lower a newer breaking commit", "v1.1.0", &["feat: a", "fix: b\n\nBREAKING CHANGE: x"]),
        ("v2.0.0", "a bang subject bumps the major", "v1.4.2", &["feat(skills)!: drop a skill", "feat: a"]),
        ("v2.0.0", "a bang on any type bumps the major", "v1.4.2", &["refactor!: move the hooks"]),
        ("v2.0.0", "a BREAKING CHANGE footer bumps the major", "v1.4.2", &["fix: tighten the gate\n\nBREAKING CHANGE: the gate now refuses an unstamped tree."]),
        ("v2.0.0", "a BREAKING-CHANGE footer bumps the major", "v1.4.2", &["fix: a\n\nBREAKING-CHANGE: x"]),
        ("", "docs, chore, test and refactor release nothing", "v1.1.0", &["docs: a", "chore(ci): bump x", "test: b", "refactor(tests): c"]),
        ("", "no commit since the tag", "v1.1.0", &[]),
        ("", "a body line shaped like a subject is not a bump", "v1.1.0", &["docs: quote a title\n\nfeat: this is prose in a body"]),
        ("", "a type that only starts with feat", "v1.1.0", &["feature: not a type"]),
        ("v0.1.0", "no tag yet: counted from 0.0.0 over all history", "", &[]),
    ];
    for (number, (want, case, tag, messages)) in cases.into_iter().enumerate() {
        let repo = repo(&format!("next-{number}"), tag, messages);
        expect(repo.path(), want, case);
    }
}

#[test]
fn only_commits_that_touch_the_binary_count() {
    let repo = repo("next-scope", "v1.1.0", &[]);
    let path = repo.path();
    commit_in(path, "plugins/core/note", "feat: a plugin skill");
    commit_in(path, "docs/note", "fix: a doc");
    expect(path, "", "commits outside the crate release nothing");
    commit_in(path, ".github/workflows/release.yml", "fix: a target");
    expect(path, "v1.1.1", "the release workflow builds the binary");
    commit_in(path, "tools/hooks-rs/Cargo.lock", "feat: bump a crate");
    expect(path, "v1.2.0", "the crate's lockfile counts");
    git(path, &["tag", "v1.2.0"]);
    commit_in(path, "plugins/core/note", "feat!: a plugin change");
    expect(
        path,
        "",
        "a breaking commit outside the crate releases nothing",
    );
}

#[test]
fn only_release_tags_move_the_starting_point() {
    let repo = repo("next-tags", "v1.1.0", &["fix: a"]);
    let path = repo.path();
    expect(path, "v1.1.1", "a commit no release covers yet");
    git(path, &["tag", "nightly"]);
    expect(
        path,
        "v1.1.1",
        "a tag on HEAD that is not a release is ignored",
    );
    commit(path, "docs: b");
    expect(path, "v1.1.1", "a tag that is not a release is skipped");
    commit(path, "feat: c");
    git(path, &["tag", "v1.2.0"]);
    git(path, &["switch", "-q", "--detach", "HEAD~1"]);
    expect(path, "", "a stale commit under a later release");
}

#[test]
fn a_release_tag_with_a_suffix_stops_the_release() {
    let repo = repo("next-suffix", "v1.1.0-rc.1", &["fix: a"]);
    let out = next_version(repo.path());
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(out.stdout, "");
    assert!(
        out.stderr.contains("'v1.1.0-rc.1' is not vX.Y.Z"),
        "{}",
        out.stderr
    );
}

// The release workflow must fail, not publish nothing on a green run.
#[test]
fn a_git_failure_is_an_error() {
    let dir = TempDir::new("next-no-repo");
    let out = run(
        hook("next-version")
            .current_dir(dir.path())
            .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir()),
        "",
    );
    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(out.stdout, "");
}

#[test]
fn the_binary_scope_does_not_depend_on_the_working_directory() {
    let repo = repo("next-cwd", "v1.1.0", &["fix: a"]);
    let path = repo.path();
    commit_in(path, "plugins/core/note", "docs: a plugin note");
    let out = run(
        hook("next-version").current_dir(path.join("plugins/core")),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(out.stdout.trim_end(), "v1.1.1", "{}", out.text());
}
