mod common;
use common::{git, isolated, run, write, Output, TempDir};
use std::path::{Path, PathBuf};

/// The script of the `Check` step, as the runner gets it.
fn script() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/plugin-tag.yml");
    let workflow = std::fs::read_to_string(path).expect("read the Plugin tag workflow");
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

fn release(repo: &Path, version: &str) {
    write(
        &repo.join("plugins/core/.claude-plugin/plugin.json"),
        &format!("{{\n  \"name\": \"core\",\n  \"version\": \"{version}\"\n}}\n"),
    );
    commit(repo, "feat: a release");
}

fn commit(repo: &Path, subject: &str) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", subject]);
}

fn repository(name: &str) -> (TempDir, PathBuf) {
    let tmp = TempDir::new(name);
    let repo = tmp.path().join("repo");
    git(tmp.path(), &["init", "-q", "-b", "main", "repo"]);
    release(&repo, "1.0.0");
    (tmp, repo)
}

fn head(repo: &Path) -> String {
    let out = run(
        isolated("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(repo),
        "",
    );
    out.stdout.trim().to_owned()
}

/// Run the step and return what it wrote for the tag job.
fn check(tmp: &TempDir, repo: &Path, git_ref: &str, plugin: &str) -> (Output, String) {
    let outputs = tmp.path().join("outputs");
    write(&outputs, "");
    let out = run(
        isolated("bash")
            .args(["-e", "-c", &script()])
            .current_dir(repo)
            .env("GITHUB_REF", git_ref)
            .env("GITHUB_OUTPUT", &outputs)
            .env("PLUGIN", plugin),
        "",
    );
    let written = std::fs::read_to_string(outputs).expect("read the step's outputs");
    (out, written)
}

#[test]
fn the_tag_goes_on_the_commit_that_changed_the_version() {
    let (tmp, repo) = repository("plugin-tag-commit");
    release(&repo, "1.1.0");
    let bump = head(&repo);
    write(&repo.join("plugins/core/docs/a.md"), "a page");
    commit(&repo, "docs: a page");

    let (out, written) = check(&tmp, &repo, "refs/heads/main", "core");

    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(written, format!("tag=core--v1.1.0\nsha={bump}\n"));
}

#[test]
fn a_later_edit_that_keeps_the_version_or_is_another_plugins_moves_no_tag() {
    let (tmp, repo) = repository("plugin-tag-later-edits");
    release(&repo, "1.1.0");
    let bump = head(&repo);
    write(
        &repo.join("plugins/core/.claude-plugin/plugin.json"),
        "{\n  \"name\": \"core\",\n  \"description\": \"new\",\n  \"version\": \"1.1.0\"\n}\n",
    );
    commit(&repo, "docs: describe core");
    write(
        &repo.join("plugins/guards/.claude-plugin/plugin.json"),
        "{\n  \"name\": \"guards\",\n  \"version\": \"2.0.0\"\n}\n",
    );
    commit(&repo, "feat: a guards release");

    let (out, written) = check(&tmp, &repo, "refs/heads/main", "core");

    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(written, format!("tag=core--v1.1.0\nsha={bump}\n"));
}

#[test]
fn a_version_that_is_not_x_y_z_is_refused() {
    let (tmp, repo) = repository("plugin-tag-version");

    for version in ["1.2", "1.2.3-rc.1"] {
        release(&repo, version);

        let (out, written) = check(&tmp, &repo, "refs/heads/main", "core");

        assert_eq!(out.code, 1, "{version}: {}", out.text());
        assert_eq!(written, "", "{version}");
    }
}

#[test]
fn a_version_a_merge_brought_is_tagged_on_the_trunk() {
    let (tmp, repo) = repository("plugin-tag-merge");
    git(&repo, &["checkout", "-q", "-b", "feature"]);
    release(&repo, "1.1.0");
    git(&repo, &["checkout", "-q", "main"]);
    git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", "feature"]);
    let merge = head(&repo);

    let (out, written) = check(&tmp, &repo, "refs/heads/main", "core");

    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(written, format!("tag=core--v1.1.0\nsha={merge}\n"));
}

#[test]
fn a_branch_and_a_name_that_is_no_plugin_are_refused() {
    let (tmp, repo) = repository("plugin-tag-refused");

    for (git_ref, plugin) in [
        ("refs/heads/feature", "core"),
        ("refs/heads/main", "none"),
        ("refs/heads/main", "../plugins/core"),
        ("refs/heads/main", "core/../core"),
    ] {
        let (out, written) = check(&tmp, &repo, git_ref, plugin);

        assert_eq!(out.code, 1, "{git_ref} {plugin}: {}", out.text());
        assert_eq!(written, "", "{git_ref} {plugin}");
    }
}
