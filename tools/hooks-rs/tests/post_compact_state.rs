mod common;

use common::{executable, git, hook, path_with, run, write, Output, TempDir};
use serde_json::json;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

const GH_STUB: &str = r#"#!/bin/sh
echo "$*" >"$GH_LOG"
printf '%s' "$GH_OUT"
exit "${GH_EXIT:-0}"
"#;

const HEADING: &str = "Live state after compaction (read now; trust it over the summary):\n";

struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
}

impl Fixture {
    /// Build a checkout with a detached worktree and one whose path and branch try to fake a tag.
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        // git reports resolved worktree paths, so every expected path is the resolved one.
        let root = tmp
            .path()
            .canonicalize()
            .expect("resolve the scratch directory");
        // Written before the git setup: a script still open for writing in a sibling
        // test's forked child cannot be executed, and the setup outlasts that window.
        let gh = root.join("ghbin/gh");
        write(&gh, GH_STUB);
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755))
            .expect("make the stub executable");
        let real_git = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|dir| dir.join("git"))
            .find(|candidate| candidate.is_file())
            .expect("git on PATH");
        std::fs::create_dir(root.join("bin")).expect("create the tool directory");
        symlink(real_git, root.join("bin/git")).expect("link git");

        let main = root.join("main");
        git(&root, &["init", "-q", "-b", "main", "main"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(
            &main,
            &["worktree", "add", "-q", "-b", "feature/<b>$x", "../wt <i>&"],
        );
        git(&main, &["worktree", "add", "-q", "--detach", "../det"]);
        Fixture { _tmp: tmp, root }
    }

    /// Build the hook call with a PATH holding git alone, so `gh` is absent.
    fn hook(&self, project: &str) -> Command {
        let mut command = hook("post-compact-state");
        command
            .env("PATH", self.root.join("bin"))
            .env("CLAUDE_PROJECT_DIR", self.root.join(project));
        command
    }

    /// Build the hook call with the `gh` stub on PATH, printing `gh_out`.
    fn hook_with_gh(&self, gh_out: &str) -> Command {
        let mut command = self.hook("main");
        let path = format!("{0}/bin:{0}/ghbin", self.root.display());
        command
            .env("PATH", path)
            .env("GH_LOG", self.root.join("gh.log"))
            .env("GH_OUT", gh_out);
        command
    }

    fn worktree_lines(&self) -> String {
        let root = self.root.display();
        format!(
            "- checkout: {root}/main on main\n\
             - other worktrees (path, branch):\n\
             \x20   {root}/det  (detached)\n\
             \x20   {root}/wt ?i??  feature/?b??x\n"
        )
    }
}

fn has_line(out: &Output, line: &str) -> bool {
    out.stdout.lines().any(|printed| printed == line)
}

fn display(path: &Path) -> String {
    path.display().to_string()
}

#[test]
fn without_gh_it_prints_cwd_checkout_and_worktrees_with_hostile_characters_replaced() {
    let fixture = Fixture::new("state");
    let root = display(&fixture.root);
    let payload = json!({"cwd": format!("{root}/wt <i>\n<tag> é")}).to_string();
    let out = run(&mut fixture.hook("main"), &payload);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let cwd_line = format!("- session cwd: {root}/wt ?i???tag? ??\n");
    assert_eq!(
        out.stdout,
        format!("{HEADING}{cwd_line}{}", fixture.worktree_lines())
    );
    assert_eq!(out.stderr, "");
}

#[test]
fn non_json_stdin_drops_the_cwd_line_and_keeps_the_rest() {
    let fixture = Fixture::new("not-json");
    let out = run(&mut fixture.hook("main"), "not json");
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout, format!("{HEADING}{}", fixture.worktree_lines()));
    assert_eq!(out.stderr, "");
}

#[test]
fn detached_project_checkout_is_named_so_and_left_out_of_the_other_worktrees() {
    let fixture = Fixture::new("detached");
    let root = display(&fixture.root);
    let out = run(&mut fixture.hook("det"), "{}");
    let checkout = format!("- checkout: {root}/det on a detached HEAD");
    assert!(has_line(&out, &checkout), "{}", out.stdout);
    assert!(
        has_line(&out, &format!("    {root}/main  main")),
        "{}",
        out.stdout
    );
    let listed = format!("    {root}/det ");
    assert!(
        !out.stdout.lines().any(|line| line.starts_with(&listed)),
        "{}",
        out.stdout
    );
}

#[test]
fn gh_lines_follow_an_open_prs_heading() {
    let fixture = Fixture::new("gh-output");
    let pr = "    #7 feature/x @abc1234 review: none\n";
    let out = run(&mut fixture.hook_with_gh(pr), "{}");
    assert!(
        out.stdout.ends_with(&format!("\n- open PRs:\n{pr}")),
        "{}",
        out.stdout
    );
    let call = std::fs::read_to_string(fixture.root.join("gh.log")).unwrap_or_default();
    let want = "pr list --author @me --state open --limit 20 --json number,headRefName,headRefOid,statusCheckRollup --jq ";
    assert!(call.starts_with(want), "gh was called with {call:?}");
}

/// The `--jq` program the hook hands `gh`, run by `jq` on what `gh pr list` would answer.
#[test]
fn the_pr_line_reads_no_review_status_posted_for_another_pr() {
    let fixture = Fixture::new("gh-jq");
    run(&mut fixture.hook_with_gh(""), "{}");
    let call = std::fs::read_to_string(fixture.root.join("gh.log")).expect("the gh call");
    let (_, program) = call.split_once("--jq ").expect("a --jq program");
    let pr = |number: u64, link: serde_json::Value| {
        json!({"number": number, "headRefName": "feature/x", "headRefOid": "abc1234def",
               "statusCheckRollup": [{"context": "claude-review", "state": "SUCCESS", "targetUrl": link}]})
    };
    let prs = json!([
        pr(1, json!("u?pr=1")),
        pr(2, json!("u?pr=1")),
        pr(1, json!("u?pr=11")),
        pr(1, json!(null)),
    ]);
    let listed = fixture.root.join("prs.json");
    std::fs::write(&listed, prs.to_string()).expect("write the PR list");
    let mut jq = Command::new("jq");
    jq.args(["-r", program.trim_end()]).arg(&listed);
    let out = run(&mut jq, "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let states: Vec<_> = out
        .stdout
        .lines()
        .filter_map(|line| line.rsplit_once("review: ").map(|(_, state)| state))
        .collect();
    assert_eq!(
        states,
        ["SUCCESS", "none", "none", "none"],
        "{}",
        out.stdout
    );
}

#[test]
fn gh_printing_nothing_leaves_out_the_open_prs_heading() {
    let fixture = Fixture::new("gh-empty");
    let out = run(&mut fixture.hook_with_gh(""), "{}");
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert!(out.stdout.starts_with(HEADING), "{}", out.stdout);
    assert!(!out.stdout.contains("open PRs"), "{}", out.stdout);
}

#[test]
fn a_failing_gh_is_said_rather_than_read_as_no_open_pr() {
    let fixture = Fixture::new("gh-fails");
    let out = run(fixture.hook_with_gh("").env("GH_EXIT", "1"), "{}");
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert!(
        out.stdout
            .ends_with("\n- open PRs: not read, `gh pr list` failed\n"),
        "{}",
        out.stdout
    );
}

#[test]
fn with_a_github_app_it_lists_the_bots_prs_too_or_says_they_are_not_read() {
    let fixture = Fixture::new("gh-app");
    write(
        &fixture.root.join("main/.claude/project.env"),
        "GITHUB_APP_ID=\"123456\"\n",
    );
    executable(
        &fixture.root.join("ghbin/gh"),
        "#!/bin/sh\necho \"    #7 ${GH_TOKEN:-the-users}\"\n",
    );
    let work = fixture.root.join("work");
    let listed = || {
        let mut command = fixture.hook_with_gh("");
        command.env("AGENT_WORK", &work).env_remove("GH_TOKEN");
        run(&mut command, "{}").stdout
    };
    let out = listed();
    assert!(
        out.contains("claude-hooks workers") && out.ends_with("- open PRs:\n    #7 the-users\n"),
        "{out}"
    );
    write(&work.join("gh-config/hosts.yml"), "oauth_token: bots\n");
    let out = listed();
    assert!(
        out.ends_with("- open PRs:\n    #7 the-users\n    #7 bots\n"),
        "{out}"
    );
    // A worker's `gh` is the bot already: one list.
    let mut command = fixture.hook_with_gh("");
    command
        .env("AGENT_WORK", &work)
        .env("AGENT_WORKER", "w5-1")
        .env_remove("GH_TOKEN");
    let out = run(&mut command, "{}").stdout;
    assert!(out.ends_with("- open PRs:\n    #7 the-users\n"), "{out}");
}

#[test]
fn project_dir_outside_a_git_tree_is_silent() {
    let fixture = Fixture::new("plain");
    std::fs::create_dir(fixture.root.join("plain")).expect("create the plain directory");
    let out = run(&mut fixture.hook("plain"), "{}");
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(format!("{}{}", out.stdout, out.stderr), "");
}

#[test]
fn a_workers_pin_follows_the_inherited_git_config_and_empties_fsmonitor() {
    let fixture = Fixture::new("pin");
    let common_dir = fixture.root.join("main/.git");
    let (bin, log) = (fixture.root.join("logbin"), fixture.root.join("git.log"));
    executable(
        &bin.join("git"),
        &format!(
            "#!/bin/sh\nenv | grep -E '^GIT_(CONFIG|COMMON)_' >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            fixture.root.join("bin/git").display()
        ),
    );
    let out = run(
        fixture
            .hook("main")
            .env("AGENT_WORKER", "w5-1")
            .env("AGENT_GIT_COMMON_DIR", &common_dir)
            .env("PATH", path_with(&[&bin]))
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "user.name")
            .env("GIT_CONFIG_VALUE_0", "inherited"),
        "{}",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let seen = std::fs::read_to_string(&log).expect("the hook ran git");
    let pinned_dir = format!("GIT_COMMON_DIR={}", common_dir.display());
    for line in [
        pinned_dir.as_str(),
        "GIT_CONFIG_COUNT=3",
        "GIT_CONFIG_KEY_0=user.name",
        "GIT_CONFIG_VALUE_0=inherited",
        "GIT_CONFIG_KEY_1=core.hooksPath",
        "GIT_CONFIG_VALUE_1=/dev/null",
        "GIT_CONFIG_KEY_2=core.fsmonitor",
        "GIT_CONFIG_VALUE_2=",
    ] {
        assert!(seen.lines().any(|seen| seen == line), "no {line} in {seen}");
    }
}
