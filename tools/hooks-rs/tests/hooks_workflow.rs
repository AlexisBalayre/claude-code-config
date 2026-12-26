mod common;
use common::{commit, git, hooks_scope, hooks_workflow, step, write, TempDir};
use std::path::{Path, PathBuf};

/// A repository whose `base` ref holds the crate, a listed file and an unlisted one.
fn repo(tmp: &TempDir) -> PathBuf {
    let repo = tmp.path().join("repo");
    git(tmp.path(), &["init", "-q", "-b", "main", "repo"]);
    commit(&repo, "tools/hooks-rs/Cargo.toml", "[package]\n");
    commit(&repo, "setup.sh", "1\n2\n3\n4\n5\n");
    commit(&repo, "docs/a.md", "text\n");
    git(&repo, &["update-ref", "refs/heads/base", "HEAD"]);
    repo
}

/// Whether the Scope step takes the PR that `change` makes.
fn takes(test: &str, change: impl FnOnce(&Path)) -> bool {
    let tmp = TempDir::new(test);
    let repo = repo(&tmp);
    change(&repo);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "pr"]);
    let (out, untouched) = hooks_scope(&repo, "base");
    assert_eq!(out.code, 0, "{}", out.text());
    !untouched
}

#[test]
fn a_deleted_listed_file_counts_as_touched() {
    assert!(takes("hooks-delete", |repo| {
        std::fs::remove_file(repo.join("setup.sh")).expect("delete the file");
    }));
}

#[test]
fn a_listed_file_moved_away_counts_as_touched() {
    assert!(takes("hooks-rename", |repo| {
        std::fs::rename(repo.join("setup.sh"), repo.join("docs/b.md")).expect("move the file");
    }));
}

#[test]
fn a_change_to_the_crate_alone_counts_as_touched() {
    assert!(takes("hooks-crate", |repo| {
        write(&repo.join("tools/hooks-rs/src/a.rs"), "fn a() {}\n");
    }));
}

#[test]
fn the_guards_pages_alone_are_untouched() {
    assert!(!takes("hooks-pages", |repo| {
        write(&repo.join("plugins/guards/docs/commands/verify.md"), "a\n");
    }));
}

#[test]
fn a_failed_listing_is_red_and_skips_nothing() {
    let tmp = TempDir::new("hooks-bad-base");
    let (out, untouched) = hooks_scope(&repo(&tmp), "no-such-ref");
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(!untouched);
}

#[test]
fn every_pr_gets_the_check_a_retargeted_one_included() {
    let workflow = hooks_workflow();
    let lines: Vec<_> = workflow.lines().map(str::trim).collect();
    assert!(!lines.iter().any(|line| line.starts_with("paths")));
    assert!(lines.contains(&"types: [opened, synchronize, reopened, edited]"));
    // A job-level `if:` would report a skipped job, which passes a required check.
    assert!(!workflow.lines().any(|line| line.starts_with("    if:")));
}

#[test]
fn both_required_jobs_test_what_lands() {
    let merges = hooks_workflow()
        .lines()
        .filter(|line| line.trim() == "- name: Merge the head into the base")
        .count();
    assert_eq!(merges, 2);
}

#[test]
fn only_the_build_steps_wait_on_the_scope() {
    let workflow = hooks_workflow();
    let gated = |name: &str| {
        step(&workflow, name)
            .iter()
            .any(|line| line.trim() == "if: steps.scope.outputs.untouched != 'true'")
    };
    for name in [
        "Format",
        "Clippy",
        "Install tmux",
        "Install bubblewrap",
        "Test",
    ] {
        assert!(gated(name), "{name} runs on an untouched PR");
    }
    for name in ["Merge the head into the base", "Scope"] {
        assert!(!gated(name), "{name} is gated");
    }
}
