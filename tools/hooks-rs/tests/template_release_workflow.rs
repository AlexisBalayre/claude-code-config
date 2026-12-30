mod common;
use common::{
    executable, git, git_stdout, is_the_template, isolated, path_with, run, write, Output, TempDir,
    TEMPLATE,
};
use std::path::{Path, PathBuf};

/// The files a copy gets the skeleton of, in git's order.
const SKELETONS: [&str; 6] = [
    "AGENTS.md",
    "docs/conventions/core.md",
    "docs/conventions/testing.md",
    "docs/explanation/security-model.md",
    "docs/glossary.md",
    "docs/reference/architecture.md",
];

fn repository(path: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The script of the step named `step`, as the runner gets it.
fn script(step: &str) -> String {
    let workflow = repository(".github/workflows/template-release.yml");
    let name = format!("- name: {step}");
    let script: Vec<_> = workflow
        .lines()
        .skip_while(|line| line.trim() != name)
        .skip_while(|line| line.trim() != "run: |")
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with("          "))
        .collect();
    assert!(!script.is_empty(), "no script in the {step} step");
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
            .args(["-e", "-c", &script("Check")])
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

/// The API calls of the `Tag` step, answered from the repository the script runs in.
const FAKE_GH: &str = r#"#!/usr/bin/env bash
set -euo pipefail
[ "$1" = api ] || exit 9
case $2 in
  */contents/*)
    path=${2#*/contents/}
    object="${path#*ref=}:${path%\?*}"
    if [ "${3:-}" = -H ]; then git cat-file blob "$object"; else git rev-parse --verify -q "$object"; fi
    ;;
  */git/commits/*) git rev-parse --verify "${2##*/}^{tree}" ;;
  */git/trees)
    body=$(cat)
    export GIT_INDEX_FILE=$PWD/.git/fake-index
    git read-tree "$(jq -r .base_tree <<<"$body")"
    for ((i = 0; i < $(jq '.tree | length' <<<"$body"); i++)); do
      entry=$(jq -c ".tree[$i]" <<<"$body")
      sha=$(jq -r '.sha // empty' <<<"$entry")
      [ -n "$sha" ] || sha=$(jq -j .content <<<"$entry" | git hash-object -w --stdin)
      git update-index --add --cacheinfo "$(jq -r .mode <<<"$entry"),$sha,$(jq -r .path <<<"$entry")"
    done
    git write-tree
    ;;
  */git/commits)
    body=$(cat)
    git commit-tree "$(jq -r .tree <<<"$body")" -p "$(jq -r '.parents[0]' <<<"$body")" \
      -m "$(jq -r .message <<<"$body")"
    ;;
  */git/refs) git update-ref "${4#ref=}" "${6#sha=}" ;;
  *) exit 9 ;;
esac
"#;

/// The profile of the fixture's trunk, which lists a host.
const PROFILE: &str = "# VERIFY_ALLOWED_DOMAINS lists hosts.\nVERIFY_ALLOWED_DOMAINS=\"own.example\"\nTEST_CMD=\"\"\n";

/// A trunk commit whose six files hold its own text, with a skeleton for each of `skeletons`.
fn filled(name: &str, skeletons: &[&str]) -> (TempDir, PathBuf, String) {
    let tmp = TempDir::new(name);
    let repo = tmp.path().join("repo");
    git(tmp.path(), &["init", "-q", "-b", "main", "repo"]);
    for path in SKELETONS {
        write(&repo.join(path), &format!("own text of {path}\n"));
    }
    for path in skeletons {
        write(
            &repo.join("skeleton").join(path),
            &format!("skeleton of {path}\n"),
        );
    }
    write(&repo.join(".claude/project.env"), PROFILE);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "docs: fill"]);
    executable(&tmp.path().join("bin/gh"), FAKE_GH);
    let sha = git_stdout(&repo, &["rev-parse", "HEAD"]);
    (tmp, repo, sha)
}

fn tag(tmp: &TempDir, repo: &Path, sha: &str) -> Output {
    run(
        isolated("bash")
            .args(["-e", "-c", &script("Tag")])
            .current_dir(repo)
            .env("PATH", path_with(&[&tmp.path().join("bin")]))
            .env("GITHUB_REPOSITORY", "o/r")
            .env("GITHUB_SHA", sha)
            .env("VERSION", "template-v1.2.3")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t"),
        "",
    )
}

#[test]
fn the_tag_holds_each_skeleton_at_its_real_path_and_changes_nothing_else() {
    let (tmp, repo, sha) = filled("template-release-tag", &SKELETONS);

    let out = tag(&tmp, &repo, &sha);

    assert_eq!(out.code, 0, "{}", out.text());
    let changed = git_stdout(&repo, &["diff", "--name-only", &sha, "template-v1.2.3"]);
    let expected: Vec<_> = [".claude/project.env"]
        .into_iter()
        .chain(SKELETONS)
        .collect();
    assert_eq!(changed.lines().collect::<Vec<_>>(), expected);
    let shipped = git_stdout(&repo, &["show", "template-v1.2.3:.claude/project.env"]);
    let emptied = PROFILE.replace("\"own.example\"", "\"\"");
    assert_eq!(shipped, emptied.trim_end());
    for path in SKELETONS {
        let shown = git_stdout(&repo, &["show", &format!("template-v1.2.3:{path}")]);
        assert_eq!(shown, format!("skeleton of {path}"));
    }
    assert_eq!(
        git_stdout(&repo, &["rev-parse", "template-v1.2.3^@"]),
        sha,
        "the trunk's commit is the only parent"
    );
}

#[test]
fn a_missing_skeleton_creates_no_tag() {
    let (tmp, repo, sha) = filled("template-release-missing", &SKELETONS[..5]);

    let out = tag(&tmp, &repo, &sha);

    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(git_stdout(&repo, &["tag", "--list"]), "");
}

#[test]
fn a_host_list_that_cannot_be_emptied_creates_no_tag() {
    for (name, profile) in [
        (
            "two-lines",
            "VERIFY_ALLOWED_DOMAINS=\"a.example\nb.example\"\n",
        ),
        (
            "twice",
            "VERIFY_ALLOWED_DOMAINS=\"\"\nexport VERIFY_ALLOWED_DOMAINS=a.example\n",
        ),
        ("exported", "export VERIFY_ALLOWED_DOMAINS=\"a.example\"\n"),
        ("none", "TEST_CMD=\"\"\n"),
    ] {
        let (tmp, repo, _) = filled(&format!("template-release-{name}"), &SKELETONS);
        change(&repo, ".claude/project.env", profile);
        let sha = git_stdout(&repo, &["rev-parse", "HEAD"]);

        let out = tag(&tmp, &repo, &sha);

        assert_ne!(out.code, 0, "{name}: {}", out.text());
        assert_eq!(git_stdout(&repo, &["tag", "--list"]), "", "{name}");
    }
}

// The release empties one line of the template's profile.
#[test]
fn this_repository_sets_its_host_list_on_one_line() {
    if !is_the_template() {
        return;
    }
    let profile = repository(".claude/project.env");
    let set: Vec<_> = profile
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter(|line| line.contains("VERIFY_ALLOWED_DOMAINS"))
        .collect();
    assert_eq!(set.len(), 1, "{set:?}");
    assert!(set[0].starts_with("VERIFY_ALLOWED_DOMAINS=\""), "{set:?}");
    assert!(set[0].ends_with('"'), "{set:?}");
}

// A copy syncs these tests but keeps skeleton/ and scripts/ under vendor/, or stale at its root.
#[test]
fn this_repository_fills_the_docs_it_keeps_a_skeleton_of() {
    if !is_the_template() {
        return;
    }
    // A fork fills, leaves or deletes its own docs as it likes: only the template's CI reads them.
    let template =
        std::env::var("GITHUB_REPOSITORY").is_ok_and(|repository| repository == TEMPLATE);
    let slot = "TODO(adapt)";
    for path in SKELETONS {
        if template {
            assert!(!repository(path).contains(slot), "{path} holds a {slot}");
        }
        let skeleton = format!("skeleton/{path}");
        assert!(
            repository(&skeleton).contains(slot),
            "{skeleton} holds no {slot}"
        );
    }
}

// Bold and a bullet's marker are layout: a skeleton may keep them where `init` has prose.
#[test]
fn each_line_of_an_init_doc_starts_a_line_of_its_skeleton() {
    if !is_the_template() {
        return;
    }
    let bare = |line: &str| line.strip_prefix("- ").unwrap_or(line).replace("**", "");
    for (init, path) in [
        ("agents", "AGENTS.md"),
        ("core", "docs/conventions/core.md"),
        ("testing", "docs/conventions/testing.md"),
    ] {
        let skeleton = repository(&format!("skeleton/{path}"));
        for line in repository(&format!("tools/hooks-rs/src/init/{init}-template.md")).lines() {
            let line = bare(line);
            assert!(
                skeleton.lines().any(|twin| bare(twin).starts_with(&line)),
                "skeleton/{path} has no line starting with: {line}"
            );
        }
    }
}

#[test]
fn the_release_and_the_upstream_sync_cover_every_skeleton() {
    if !is_the_template() {
        return;
    }
    let tag = script("Tag");
    let sync = repository("scripts/upstream-sync.sh");
    for path in SKELETONS {
        assert!(tag.contains(path), "the release leaves out {path}");
        assert!(sync.contains(path), "upstream-sync.sh leaves out {path}");
    }
}
