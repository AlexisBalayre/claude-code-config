mod common;
use common::{commit, git, isolated, run, step, step_script, write, Output, TempDir};
use std::path::Path;

fn workflow() -> String {
    let workflow =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/quality.yml");
    std::fs::read_to_string(workflow).expect("read the Quality workflow")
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

    let output = tmp.path().join("output");
    let out = run(
        isolated("bash")
            .args(["-eo", "pipefail", "-c", &step_script(&workflow(), "Scope")])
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

const MANIFEST: &str = "plugins/p/.claude-plugin/plugin.json";

fn version(repo: &Path, patch: u8) {
    let manifest = format!(r#"{{"name": "p", "version": "1.0.{patch}"}}"#);
    commit(repo, MANIFEST, &manifest);
}

/// Run the merge and Agent config steps on a PR that `pr` makes, after `main` moved the base.
/// The branch point holds `plugins/loose`, which check-agent-config refuses.
fn agent_config(test: &str, main: impl FnOnce(&Path), pr: impl FnOnce(&Path)) -> Output {
    let tmp = TempDir::new(test);
    let repo = tmp.path().join("repo");
    git(tmp.path(), &["init", "-q", "-b", "main", "repo"]);
    commit(&repo, ".claude-plugin/shipped.txt", "held p\n");
    commit(&repo, "plugins/loose", "text\n");
    version(&repo, 0);
    git(&repo, &["checkout", "-qb", "pr"]);
    pr(&repo);
    git(&repo, &["checkout", "-qb", "moved", "main"]);
    main(&repo);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&repo, &["checkout", "-qb", "event", "main"]);
    git(&repo, &["merge", "-q", "--no-ff", "-m", "event", "pr"]);

    let env = tmp.path().join("env");
    let step = |name: &str, vars: &str| {
        run(
            isolated("bash")
                .args(["-eo", "pipefail", "-c", &step_script(&workflow(), name)])
                .current_dir(&repo)
                .env("BASE_REF", "main")
                .env("GITHUB_ENV", &env)
                .envs(vars.lines().filter_map(|line| line.split_once('='))),
            "",
        )
    };
    let merged = step("Merge the head into the base", "");
    assert_eq!(merged.code, 0, "{}", merged.text());
    let built = repo.join("tools/hooks-rs/target/debug");
    std::fs::create_dir_all(&built).expect("create the target folder");
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_claude-hooks"),
        built.join("claude-hooks"),
    )
    .expect("link the binary");
    let range = std::fs::read_to_string(&env).expect("read the exported range");
    step("Agent config", &range)
}

#[test]
fn agent_config_reads_a_pr_behind_the_base_as_it_lands() {
    let out = agent_config(
        "agent-behind",
        |repo| {
            git(repo, &["rm", "-q", "plugins/loose"]);
            git(repo, &["commit", "-qm", "fix"]);
        },
        |repo| commit(repo, "docs/a.md", "text\n"),
    );
    assert_eq!(out.code, 0, "{}", out.text());
}

// Both raise the version alike, so the merge is clean: only the base tip shows the collision.
#[test]
fn agent_config_refuses_the_version_the_base_already_took() {
    let out = agent_config(
        "agent-collision",
        |repo| {
            git(repo, &["rm", "-q", "plugins/loose"]);
            commit(repo, "plugins/p/README.md", "text\n");
            version(repo, 1);
        },
        |repo| {
            commit(repo, "plugins/p/LICENSE", "text\n");
            version(repo, 1);
        },
    );
    assert_ne!(out.code, 0, "{}", out.text());
    let refused = "plugins/p changed: raise its version above 1.0.1";
    assert!(out.stderr.contains(refused), "{}", out.text());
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
