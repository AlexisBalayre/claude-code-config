mod common;
use common::{
    commit, git, hooks_scope, hooks_workflow, isolated, run, step, step_script, write, TempDir,
};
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
    let workflow = hooks_workflow();
    let (hooks, macos) = workflow
        .split_once("\n  sandbox-macos:")
        .expect("the macOS job");
    for (test, job) in [("hooks-merge", hooks), ("sandbox-merge", macos)] {
        let tmp = TempDir::new(test);
        let repo = repo(&tmp);
        let sha = |name: &str| {
            let out = run(
                isolated("git").current_dir(&repo).args(["rev-parse", name]),
                "",
            );
            assert_eq!(out.code, 0, "{}", out.text());
            out.stdout.trim().to_owned()
        };
        git(&repo, &["checkout", "-qb", "pr", "base"]);
        commit(&repo, "setup.sh", "pr\n");
        // The event's merge commit, made before the base moved.
        git(&repo, &["checkout", "-qb", "event", "base"]);
        git(&repo, &["merge", "-q", "--no-ff", "-m", "event", "pr"]);
        git(&repo, &["checkout", "-qb", "moved", "base"]);
        commit(&repo, "docs/b.md", "moved\n");
        git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&repo, &["checkout", "-q", "event"]);

        let env = tmp.path().join("env");
        let script = step_script(job, "Merge the head into the base");
        let out = run(
            isolated("bash")
                .args(["-e", "-c", &script])
                .current_dir(&repo)
                .env("BASE_REF", "main")
                .env("GITHUB_ENV", &env),
            "",
        );
        assert_eq!(out.code, 0, "{}", out.text());
        assert_eq!(sha("HEAD^1"), sha("refs/remotes/origin/main"), "{test}");
        assert_eq!(sha("HEAD^2"), sha("pr"), "{test}");
        // Only the hooks job has a Scope step to hand the range to.
        if test == "hooks-merge" {
            let exported = std::fs::read_to_string(&env).expect("read the exported range");
            let range = format!("BASE={}\nHEAD_SHA={}\n", sha("base"), sha("pr"));
            assert_eq!(exported, range);
        }
    }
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
