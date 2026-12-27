mod common;
use common::{
    commit, git, git_stdout, hooks_scope, hooks_workflow, isolated, run, step, step_script, write,
    TempDir,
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
        let sha = |name: &str| git_stdout(&repo, &["rev-parse", name]);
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
        let exported = std::fs::read_to_string(&env).expect("read the exported range");
        let range = format!("BASE={}\nHEAD_SHA={}\n", sha("base"), sha("pr"));
        assert_eq!(exported, range, "{test}");
    }
}

fn has(job: &str, name: &str, wanted: &str) -> bool {
    step(job, name).iter().any(|line| line.trim() == wanted)
}

#[test]
fn only_the_build_steps_wait_on_the_scope() {
    let workflow = hooks_workflow();
    let (hooks, macos) = workflow
        .split_once("\n  sandbox-macos:")
        .expect("the macOS job");
    let all = [
        "Format",
        "Clippy",
        "Install tmux",
        "Install bubblewrap",
        "Test",
    ];
    for (job, build) in [(hooks, &all[..]), (macos, &["Install tmux", "Test"])] {
        let gated = |name| has(job, name, "if: steps.scope.outputs.untouched != 'true'");
        for &name in build {
            assert!(gated(name), "{name} runs on an untouched PR");
        }
        for name in ["Merge the head into the base", "Scope"] {
            assert!(!gated(name), "{name} is gated");
        }
    }
}

/// A filter would leave unrun a test compiled only on macOS, in a file it does not name.
#[test]
fn the_macos_job_runs_the_whole_suite_on_the_hooks_jobs_list() {
    let workflow = hooks_workflow();
    let (_, macos) = workflow
        .split_once("\n  sandbox-macos:")
        .expect("the macOS job");
    let unfiltered = "run: cargo test --release --locked --no-fail-fast";
    assert!(has(macos, "Test", unfiltered));
    assert!(has(macos, "Scope", "run: *scope"));
}
