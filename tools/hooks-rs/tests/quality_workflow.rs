mod common;
use common::{commit, git, isolated, run, write, TempDir};
use std::path::Path;

fn workflow() -> String {
    let workflow =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/quality.yml");
    std::fs::read_to_string(workflow).expect("read the Quality workflow")
}

/// The lines of the step `name`, up to the next step.
fn step(workflow: &str, name: &str) -> Vec<String> {
    let header = format!("- name: {name}");
    let lines: Vec<_> = workflow
        .lines()
        .skip_while(|line| line.trim() != header)
        .skip(1)
        .take_while(|line| !line.starts_with("      - "))
        .map(str::to_owned)
        .collect();
    assert!(!lines.is_empty(), "no step named {name}");
    lines
}

/// Run the scope step on a PR that `change` makes, and say whether it found it docs-only.
fn docs_only(test: &str, change: impl FnOnce(&Path)) -> bool {
    let tmp = TempDir::new(test);
    let repo = tmp.path().join("repo");
    git(tmp.path(), &["init", "-q", "-b", "main", "repo"]);
    commit(&repo, "src/a.ts", "1\n2\n3\n4\n5\n");
    git(&repo, &["update-ref", "refs/heads/base", "HEAD"]);
    change(&repo);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "pr"]);

    let script: Vec<_> = step(&workflow(), "Scope")
        .into_iter()
        .skip_while(|line| line.trim() != "run: |")
        .skip(1)
        .collect();
    assert!(!script.is_empty(), "no script in the scope step");
    let output = tmp.path().join("output");
    let out = run(
        isolated("bash")
            .args(["-eo", "pipefail", "-c", &script.join("\n")])
            .current_dir(&repo)
            .env("BASE", "base")
            .env("HEAD_SHA", "HEAD")
            .env("GITHUB_OUTPUT", &output),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    std::fs::read_to_string(output).is_ok_and(|text| text == "docs_only=true\n")
}

fn adds(test: &str, paths: &[&str]) -> bool {
    docs_only(test, |repo| {
        for path in paths {
            write(&repo.join(path), "text\n");
        }
    })
}

#[test]
fn a_pr_of_docs_pages_and_the_readme_is_docs_only() {
    assert!(adds(
        "scope-docs",
        &["README.md", "docs/a.md", "docs/how-to/b.md"]
    ));
}

#[test]
fn markdown_outside_the_docs_counts_as_code() {
    for (i, path) in [
        "tests/fixtures/case.md",
        "packages/a/README.md",
        "packages/a/docs/b.md",
        "AGENTS.md",
        ".claude/skills/x/SKILL.md",
        "plugins/core/agents/a.md",
        "docs/diagram.svg",
    ]
    .iter()
    .enumerate()
    {
        assert!(
            !adds(&format!("scope-code-{i}"), &["docs/a.md", path]),
            "{path} counts as docs"
        );
    }
}

#[test]
fn code_moved_into_the_docs_counts_as_code() {
    assert!(!docs_only("scope-rename", |repo| {
        std::fs::create_dir(repo.join("docs")).expect("create docs");
        std::fs::rename(repo.join("src/a.ts"), repo.join("docs/a.md")).expect("move the file");
    }));
}

// An adopter fills the toolchain slot with steps that carry the same `if:`, and deletes its
// TODO line: neither a count of the conditions nor that line can be pinned.
#[test]
fn a_docs_only_pr_skips_the_profile_commands_and_no_check() {
    let workflow = workflow();
    let gated = |name: &str| {
        step(&workflow, name)
            .iter()
            .any(|line| line.trim() == "if: steps.scope.outputs.docs_only != 'true'")
    };
    for name in ["Install", "Lint", "Typecheck", "Test"] {
        assert!(gated(name), "{name} runs on a docs-only PR");
    }
    for name in [
        "Build claude-hooks",
        "Dashes",
        "Agent config",
        "Plugin versions",
        "Plugin manifests",
    ] {
        assert!(!gated(name), "a docs-only PR skips {name}");
    }
}

// A step reads the output of an earlier step alone, so an adopter's toolchain step can carry
// the `if:` only below the Scope step.
#[test]
fn the_scope_is_the_first_step_after_the_merge() {
    let workflow = workflow();
    let next = workflow
        .lines()
        .skip_while(|line| line.trim() != "- name: Merge the head into the base")
        .skip(1)
        .find(|line| line.starts_with("      - "));
    assert_eq!(next.map(str::trim), Some("- name: Scope"));
}
