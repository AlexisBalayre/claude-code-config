mod common;
use common::{
    commit, executable, git, git_stdout, hooks_scope, hooks_workflow, isolated, path_with, run,
    sandbox_refuses, step, step_script, write, Output, Refused, TempDir,
};
use std::path::{Path, PathBuf};

/// The event of a PR whose title or description alone changed, as the workflow tells it.
const DESCRIPTION_EDIT: &str =
    "github.event.action == 'edited' && github.event.changes.base == null";

/// The workflow cut into its head with the `Hooks` job, the scope job and the macOS job.
fn jobs(workflow: &str) -> (&str, &str, &str) {
    let (hooks, rest) = workflow
        .split_once("\n  sandbox-scope:")
        .expect("the scope job");
    let (scope, macos) = rest
        .split_once("\n  sandbox-macos:")
        .expect("the macOS job");
    (hooks, scope, macos)
}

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

/// A repository with one commit, what `change` makes, after `base`.
fn pr(tmp: &TempDir, change: impl FnOnce(&Path)) -> PathBuf {
    let repo = repo(tmp);
    change(&repo);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "pr"]);
    repo
}

/// Whether the Scope step takes the PR that `change` makes.
fn takes(test: &str, change: impl FnOnce(&Path)) -> bool {
    let tmp = TempDir::new(test);
    let (out, untouched) = hooks_scope(&pr(&tmp, change), "base");
    assert_eq!(out.code, 0, "{}", out.text());
    !untouched
}

/// Run the scope job's Scope step on `base`..HEAD of `repo`, and return what it wrote for the
/// macOS job.
fn mac_scope(repo: &Path, base: &str) -> (Output, String) {
    let tmp = TempDir::new("mac-scope");
    let output = tmp.path().join("output");
    let workflow = hooks_workflow();
    let out = run(
        isolated("bash")
            .args(["-e", "-c", &step_script(jobs(&workflow).1, "Scope")])
            .current_dir(repo)
            .env("BASE", base)
            .env("HEAD_SHA", "HEAD")
            .env("GITHUB_OUTPUT", &output),
        "",
    );
    let written = std::fs::read_to_string(output).unwrap_or_default();
    (out, written)
}

/// What the macOS job is told for a PR that adds `file`.
fn mac_for(file: &str) -> String {
    let tmp = TempDir::new("mac-file");
    let (out, written) = mac_scope(&pr(&tmp, |repo| write(&repo.join(file), "new\n")), "base");
    assert_eq!(out.code, 0, "{}", out.text());
    written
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
    let repo = repo(&tmp);
    let (out, untouched) = hooks_scope(&repo, "no-such-ref");
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(!untouched);
    let (out, written) = mac_scope(&repo, "no-such-ref");
    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(written, "");
}

#[test]
fn what_can_differ_on_macos_takes_a_mac() {
    for file in [
        "tools/hooks-rs/src/a.rs",
        "scripts/upstream-sync.sh",
        "plugins/guards/scripts/claude-hooks-setup",
        "plugins/guards/hooks/hooks.json",
        "plugins/guards/worker/workers.tmux.conf",
        ".github/workflows/hooks-rs.yml",
    ] {
        assert_eq!(mac_for(file), "mac=true\n", "{file}");
    }
    let tmp = TempDir::new("mac-rename");
    let moved = pr(&tmp, |repo| {
        std::fs::rename(repo.join("setup.sh"), repo.join("docs/b.md")).expect("move the file");
    });
    assert_eq!(mac_scope(&moved, "base").1, "mac=true\n");
}

/// The tests feed the project's settings to setup.sh.
#[test]
fn the_project_settings_take_a_mac() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    assert_eq!(mac_for(".claude/settings.json"), "mac=true\n");
}

#[test]
fn what_reads_the_same_on_linux_takes_no_mac() {
    for file in [
        "docs/b.md",
        "plugins/guards/.claude-plugin/plugin.json",
        "plugins/guards/skills/lead/SKILL.md",
        "plugins/guards/worker/worker-prompt.md",
        ".claude/agents/new.md",
        ".github/workflows/quality.yml",
    ] {
        assert_eq!(mac_for(file), "mac=false\n", "{file}");
    }
}

#[test]
fn every_pr_gets_the_check_a_retargeted_one_included() {
    let workflow = hooks_workflow();
    let lines: Vec<_> = workflow.lines().map(str::trim).collect();
    assert!(!lines.iter().any(|line| line.starts_with("paths")));
    assert!(lines.contains(&"types: [opened, synchronize, reopened, edited]"));
}

/// A description edit skips every job, the required ones under other names, so it hides no
/// earlier result, and its run joins no group that holds a running one.
#[test]
fn a_description_edit_neither_cancels_a_run_nor_takes_a_checks_name() {
    let workflow = hooks_workflow();
    let (hooks, scope, macos) = jobs(&workflow);
    let group = format!("  group: hooks-rs-${{{{ github.ref }}}}${{{{ {DESCRIPTION_EDIT} && format('-edit-{{0}}', github.run_id) || '' }}}}\n  cancel-in-progress: ${{{{ github.run_attempt == 1 }}}}\n");
    assert!(hooks.contains(&group), "{group}");
    // A job's own group would take the edit's run too.
    assert!(!workflow.lines().any(|line| line == "    concurrency:"));
    let skipped = format!("    if: ${{{{ !({DESCRIPTION_EDIT}) }}}}");
    for job in [hooks, scope] {
        assert!(job.lines().any(|line| line == skipped), "{skipped}");
    }
    // A skipped job passes a required check, so neither required one may skip under its name.
    for (job, check) in [(hooks, "Hooks"), (macos, "Sandbox (macOS)")] {
        let name = format!(
            "    name: ${{{{ {DESCRIPTION_EDIT} && '{check}, description edit' || '{check}' }}}}"
        );
        assert!(job.lines().any(|line| line == name), "{name}");
    }
    let condition = format!("    if: ${{{{ (!cancelled() || needs.sandbox-scope.result != 'success') && !({DESCRIPTION_EDIT}) }}}}");
    assert!(macos.lines().any(|line| line == condition), "{condition}");
}

/// The scope job's answer picks the runner, and no answer picks Linux, where the job fails:
/// an empty runner would never start it.
#[test]
fn the_macos_job_takes_a_mac_only_when_told_to() {
    let workflow = hooks_workflow();
    let (_, scope, macos) = jobs(&workflow);
    assert!(scope.contains("      mac: ${{ steps.scope.outputs.mac }}\n"));
    for line in [
        "    needs: sandbox-scope",
        "    runs-on: ${{ needs.sandbox-scope.result == 'success' && needs.sandbox-scope.outputs.mac == 'true' && 'macos-15' || 'ubuntu-24.04' }}",
    ] {
        assert!(macos.lines().any(|found| found == line), "{line}");
    }
}

#[test]
fn the_macos_job_is_red_unless_the_scope_job_decided() {
    let workflow = hooks_workflow();
    let (_, _, macos) = jobs(&workflow);
    let check = "Check the scope";
    // It runs in a cancelled run too, and it is the first step.
    assert!(has(macos, check, "if: always()"));
    assert!(macos.find(check) < macos.find("- uses:"));
    assert!(has(
        macos,
        check,
        "SCOPE: ${{ needs.sandbox-scope.result }}"
    ));
    assert!(has(
        macos,
        check,
        "MAC: ${{ needs.sandbox-scope.outputs.mac }}"
    ));
    let script = step_script(macos, check);
    for (result, mac, passes) in [
        ("success", "true", true),
        ("success", "false", true),
        ("success", "", false),
        ("failure", "", false),
        ("failure", "false", false),
        ("cancelled", "", false),
        ("skipped", "", false),
    ] {
        let out = run(
            isolated("bash")
                .args(["-e", "-c", &script])
                .env("SCOPE", result)
                .env("MAC", mac),
            "",
        );
        assert_eq!(out.code == 0, passes, "{result} {mac}: {}", out.text());
    }
}

#[test]
fn every_job_tests_what_lands() {
    let workflow = hooks_workflow();
    let (hooks, scope, macos) = jobs(&workflow);
    let merge = "Merge the head into the base";
    for job in [hooks, scope, macos] {
        assert!(has(job, merge, "BASE_REF: ${{ github.base_ref }}"));
    }
    assert!(has(scope, merge, "run: *merge"));
    assert!(has(macos, merge, "run: *merge"));

    let tmp = TempDir::new("hooks-merge");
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
    let out = run(
        isolated("bash")
            .args(["-e", "-c", &step_script(hooks, merge)])
            .current_dir(&repo)
            .env("BASE_REF", "main")
            .env("GITHUB_ENV", &env),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(sha("HEAD^1"), sha("refs/remotes/origin/main"));
    assert_eq!(sha("HEAD^2"), sha("pr"));
    let exported = std::fs::read_to_string(&env).expect("read the exported range");
    let range = format!("BASE={}\nHEAD_SHA={}\n", sha("base"), sha("pr"));
    assert_eq!(exported, range);
}

fn has(job: &str, name: &str, wanted: &str) -> bool {
    step(job, name).iter().any(|line| line.trim() == wanted)
}

#[test]
fn only_the_build_steps_wait_on_the_scope() {
    let workflow = hooks_workflow();
    let (hooks, _, macos) = jobs(&workflow);
    let gated = |name| has(hooks, name, "if: steps.scope.outputs.untouched != 'true'");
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
    // Every step of the macOS job but the two checks, the checkout too: on Linux it does nothing.
    let waits = "if: needs.sandbox-scope.outputs.mac == 'true'";
    let steps = macos.lines().filter(|line| line.starts_with("      - "));
    let waiting = macos.lines().filter(|line| line.trim() == waits);
    assert_eq!(waiting.count(), steps.count() - 2);
}

/// A rerun cancels no run, so one can end after a retarget's run: it must not pass on the old
/// base.
#[test]
fn a_rerun_fails_when_the_prs_base_changed() {
    let workflow = hooks_workflow();
    let (_, _, macos) = jobs(&workflow);
    let check = "Check the base";
    for line in [
        "if: github.run_attempt != 1",
        "GH_TOKEN: ${{ github.token }}",
        "BASE_REF: ${{ github.base_ref }}",
        "PR: ${{ github.event.pull_request.number }}",
    ] {
        assert!(has(macos, check, line), "{line}");
    }
    assert!(macos.find(check) < macos.find("- uses:"));
    assert!(macos.contains("\n    permissions:\n      contents: read\n      pull-requests: read\n"));

    let tmp = TempDir::new("hooks-base");
    let script = step_script(macos, check);
    assert!(!script.contains("${{"));
    for (gh, passes) in [
        ("echo main", true),
        ("echo release", false),
        ("exit 1", false),
    ] {
        let stub = format!(
            "#!/bin/sh\n[ \"$*\" = 'api repos/o/r/pulls/5 --jq .base.ref' ] || exit 1\n{gh}\n"
        );
        executable(&tmp.path().join("bin/gh"), &stub);
        let out = run(
            isolated("bash")
                .args(["-e", "-c", &script])
                .env("PATH", path_with(&[&tmp.path().join("bin")]))
                .env("GITHUB_REPOSITORY", "o/r")
                .env("BASE_REF", "main")
                .env("PR", "5"),
            "",
        );
        assert_eq!(out.code == 0, passes, "{gh}: {}", out.text());
    }
}

/// A filter would leave unrun a test compiled only on macOS, in a file it does not name.
#[test]
fn the_macos_job_runs_the_whole_suite() {
    let workflow = hooks_workflow();
    let (_, _, macos) = jobs(&workflow);
    let unfiltered = "run: cargo test --release --locked --no-fail-fast";
    assert!(has(macos, "Test", unfiltered));
    assert!(has(macos, "Test", "working-directory: tools/hooks-rs"));
}
