mod common;
use common::{commit, git, isolated, run, write, TempDir};
use std::path::Path;

/// The `run` script of the PR size workflow's counting step, as CI runs it.
fn count_script() -> String {
    let workflow =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/pr-size.yml");
    let workflow = std::fs::read_to_string(workflow).expect("read the PR Size workflow");
    let script: Vec<_> = workflow
        .lines()
        .skip_while(|line| line.trim() != "- name: Count production lines")
        .skip_while(|line| line.trim() != "run: |")
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with("          "))
        .collect();
    assert!(!script.is_empty(), "no script in the counting step");
    script.join("\n")
}

/// Run the step on the merge commit of a PR that adds 5 lines to `src/a.ts` and one line to
/// `file`, which the base holds as `base` when not None.
fn counts_in_full(test: &str, file: &str, base: Option<&str>, line: &str) {
    let tmp = TempDir::new(test);
    let repo = tmp.path().join("repo");
    git(tmp.path(), &["init", "-q", "-b", "main", "repo"]);
    commit(&repo, "README.md", "base\n");
    if let Some(text) = base {
        commit(&repo, file, text);
    }
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&repo, &["checkout", "-q", "-b", "pr"]);
    commit(&repo, "src/a.ts", "1\n2\n3\n4\n5\n");
    commit(&repo, file, &format!("{}{line}\n", base.unwrap_or("")));
    git(&repo, &["checkout", "-q", "main"]);
    git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", "pr"]);
    let built = repo.join("tools/hooks-rs/target/debug/claude-hooks");
    write(&built, "");
    std::fs::remove_file(&built).expect("clear the binary's place");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_claude-hooks"), &built)
        .expect("link the binary");

    let out = run(
        isolated("bash")
            .args(["-e", "-c", &count_script()])
            .current_dir(&repo)
            .env("BASE_REF", "main")
            .env("GITHUB_STEP_SUMMARY", tmp.path().join("summary")),
        "",
    );

    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        out.stdout.contains("PR adds 6 production lines over main"),
        "{}",
        out.text()
    );
}

#[test]
fn a_pr_that_skips_its_own_paths_is_counted_in_full() {
    counts_in_full(
        "pr-size-keys",
        ".claude/project.env",
        Some("GIT_TRUNK=main\n"),
        "SIZE_SKIP_PATHS_REGEX=\"^src/\"",
    );
}

#[test]
fn a_pr_that_adds_the_profile_is_counted_in_full() {
    counts_in_full(
        "pr-size-new-profile",
        ".claude/project.env",
        None,
        "SIZE_SKIP_PATHS_REGEX=\"^src/\"",
    );
}

#[test]
fn a_pr_that_marks_its_paths_no_diff_is_counted_in_full() {
    counts_in_full("pr-size-attributes", ".gitattributes", None, "src/** -diff");
}
