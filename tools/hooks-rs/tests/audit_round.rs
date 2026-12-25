mod common;

use common::{git, hook, run, write, Output, TempDir};
use std::path::PathBuf;
use std::process::Command;

const BODY: &str = "## Goal\ng\n\n## What changed\nc\n\n## Done\nd\n\n## Merge danger\nm\n\nCloses #1\n\nProof: test: ran it\n";

/// A checkout `main` with origin's trunk, and the worktree `.worktrees/issue-1` whose one commit
/// carries the trailer of worker `w-1`.
struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    tree: PathBuf,
    work: PathBuf,
}

impl Fixture {
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let (main, work) = (root.join("main"), root.join("work"));
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&root, &["init", "-q", "-b", "main", "main"]);
        let url = root.join("origin.git").display().to_string();
        git(&main, &["remote", "add", "origin", &url]);
        write(&main.join(".gitignore"), ".worktrees/\n");
        write(&main.join("a.txt"), "a\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "a"]);
        git(&main, &["push", "-q", "origin", "main"]);
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature/issue-1",
                ".worktrees/issue-1",
            ],
        );
        let tree = main.join(".worktrees/issue-1");
        let fixture = Fixture {
            tmp,
            main,
            tree,
            work,
        };
        fixture.commit("b.txt", "fine\n", "Agent-Session: w-1");
        fixture
    }

    fn commit(&self, file: &str, text: &str, trailer: &str) {
        write(&self.tree.join(file), text);
        git(&self.tree, &["add", "-A"]);
        let mut args = vec!["commit", "-q", "-m", "change"];
        if !trailer.is_empty() {
            args.extend(["-m", trailer]);
        }
        git(&self.tree, &args);
    }

    fn body(&self, text: &str) -> PathBuf {
        let path = self.tmp.path().canonicalize().unwrap().join("pr.md");
        write(&path, text);
        path
    }

    fn command(&self, dir: &PathBuf) -> Command {
        let mut command = hook("audit-round");
        command.current_dir(dir).env("AGENT_WORK", &self.work);
        command.env_remove("AGENT_WORKER");
        command
    }

    fn round(&self, extra: &[&str]) -> Output {
        run(self.command(&self.main).arg("w-1").args(extra), "")
    }
}

fn last(out: &Output) -> &str {
    out.stdout.lines().last().unwrap_or_default()
}

#[test]
fn a_clean_round_passes() {
    let fixture = Fixture::new("round-clean");
    let body = fixture.body(BODY);
    let out = fixture.round(&["--body", body.to_str().unwrap()]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(last(&out), "PASS");
    assert!(
        out.stdout.contains("Agent-Session: w-1 change"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("b.txt"), "{}", out.stdout);
    assert!(out.stdout.contains("body: ok"), "{}", out.stdout);
    assert!(out.stdout.contains("AUDIT ok "), "{}", out.stdout);
}

#[test]
fn a_commit_without_the_trailer_fails() {
    let fixture = Fixture::new("round-trailer");
    fixture.commit("c.txt", "more\n", "");
    let out = fixture.round(&[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: trailer");
    assert!(
        out.stdout.contains("Agent-Session: MISSING change"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("body: skipped"), "{}", out.stdout);
}

#[test]
fn an_audit_hit_fails_without_printing_the_term() {
    let fixture = Fixture::new("round-audit");
    write(
        &fixture.work.join("private/audit-terms.txt"),
        "other\n\nsecretname\n",
    );
    fixture.commit("c.txt", "secretname was here\n", "Agent-Session: w-1");
    let out = fixture.round(&[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: audit");
    assert!(out.stdout.contains("AUDIT hit term #2 "), "{}", out.stdout);
    assert!(
        !out.stdout.to_lowercase().contains("secretname"),
        "{}",
        out.stdout
    );
}

#[test]
fn another_workers_trailer_fails() {
    let fixture = Fixture::new("round-other");
    fixture.commit("c.txt", "more\n", "Agent-Session: w-2");
    let out = fixture.round(&[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: trailer");
    assert!(
        out.stdout.contains("Agent-Session: MISSING change"),
        "{}",
        out.stdout
    );
}

#[test]
fn the_body_is_audited_too() {
    let fixture = Fixture::new("round-body-audit");
    let body = fixture.body(&BODY.replace("Closes #1", "ask me@example.org\n\nCloses #1"));
    let out = fixture.round(&["--body", body.to_str().unwrap()]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: audit");
}

#[test]
fn an_unreadable_terms_file_is_refused() {
    let fixture = Fixture::new("round-terms-link");
    let dir = fixture.work.join("private");
    write(&dir.join("real.txt"), "x\n");
    std::os::unix::fs::symlink(dir.join("real.txt"), dir.join("audit-terms.txt"))
        .expect("plant the link");
    let out = fixture.round(&[]);
    assert_eq!(out.code, 2, "{}", out.text());
}

#[test]
fn a_dash_fails_on_its_own() {
    let fixture = Fixture::new("round-dash");
    fixture.commit("c.txt", "a \u{2014} b\n", "Agent-Session: w-1");
    let out = fixture.round(&[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: dash");
}

#[test]
fn a_body_missing_its_layout_fails() {
    let fixture = Fixture::new("round-body");
    let body = fixture.body("## Goal\ng\n");
    let out = fixture.round(&["--body", body.to_str().unwrap()]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: body");
    assert!(out.stdout.contains("no ## Done heading"), "{}", out.stdout);
}

#[test]
fn every_failure_is_listed() {
    let fixture = Fixture::new("round-all");
    fixture.commit("c.txt", "a \u{2014} b me@example.org\n", "");
    let body = fixture.body("x\n");
    let out = fixture.round(&["--body", body.to_str().unwrap()]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: trailer, audit, dash, body");
}

#[test]
fn it_refuses_a_worker_session_a_worktree_and_a_linked_body() {
    let fixture = Fixture::new("round-refuse");
    let out = run(
        fixture
            .command(&fixture.main)
            .env("AGENT_WORKER", "w-1")
            .arg("w-1"),
        "",
    );
    assert_eq!(out.code, 2, "{}", out.text());
    let out = run(fixture.command(&fixture.tree).arg("w-1"), "");
    assert_eq!(out.code, 2, "{}", out.text());
    let body = fixture.body(BODY);
    let link = body.with_file_name("link.md");
    std::os::unix::fs::symlink(&body, &link).expect("plant the link");
    let out = fixture.round(&["--body", link.to_str().unwrap()]);
    assert_eq!(out.code, 2, "{}", out.text());
    let out = run(fixture.command(&fixture.main).arg("nobody"), "");
    assert_eq!(out.code, 2, "{}", out.text());
}

#[test]
fn a_trailer_value_must_be_the_worker_whole() {
    let fixture = Fixture::new("round-rebased");
    fixture.commit("c.txt", "more\n", "Agent-Session: w-1 (rebased)");
    let out = fixture.round(&[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: trailer");
}

#[test]
fn it_finds_the_branch_by_prefix_and_slug_and_refuses_two() {
    let fixture = Fixture::new("round-branch");
    let rename = |from: &str, to: &str| git(&fixture.main, &["branch", "-m", from, to]);
    rename("feature/issue-1", "feature/issue-1-slug");
    let out = fixture.round(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
    git(&fixture.main, &["branch", "feature/issue-1"]);
    let out = fixture.round(&[]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(
        out.stderr.contains("more than one branch"),
        "{}",
        out.stderr
    );
    git(&fixture.main, &["branch", "-D", "feature/issue-1"]);

    let env = fixture.main.join(".claude").join("project.env");
    write(&env, "WORKTREE_BRANCH_PREFIX=work\n");
    let out = fixture.round(&[]);
    assert_eq!(out.code, 2, "{}", out.text());
    rename("feature/issue-1-slug", "work/issue-1");
    let out = fixture.round(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_nested_ref_is_no_branch_of_the_issue() {
    let fixture = Fixture::new("round-nested");
    git(
        &fixture.main,
        &["branch", "-m", "feature/issue-1", "feature/issue-1-slug"],
    );
    // Neither is a branch of the issue, though both match the patterns the lookup lists.
    for nested in ["feature/issue-1-other/nested", "feature/issue-1/x"] {
        git(&fixture.main, &["branch", nested]);
    }
    let out = fixture.round(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        out.stdout.contains("Agent-Session: w-1 change"),
        "{}",
        out.stdout
    );
}

#[test]
fn a_repeated_or_unknown_option_is_a_usage_error() {
    let fixture = Fixture::new("round-usage");
    let body = fixture.body(BODY);
    let body = body.to_str().unwrap();
    let cases: [&[&str]; 3] = [
        &["--title", "a", "--title", "b"],
        &["--body", body, "--body", body],
        &["--bogus", "x"],
    ];
    for case in cases {
        let out = fixture.round(case);
        assert_eq!(out.code, 2, "{case:?}: {}", out.text());
        assert!(out.stderr.contains("usage:"), "{case:?}: {}", out.stderr);
    }
}

#[test]
fn the_title_is_audited_and_checked_for_dashes() {
    let fixture = Fixture::new("round-title");
    let out = fixture.round(&["--title", "feat: fine"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let out = fixture.round(&["--title", "feat: a \u{2014} b"]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: dash");
    let out = fixture.round(&["--title", "feat: me@example.org"]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(last(&out), "FAIL: audit");
    let out = fixture.round(&["--title"]);
    assert_eq!(out.code, 2, "{}", out.text());
}

#[test]
fn a_short_diff_is_printed_before_the_verdict() {
    let fixture = Fixture::new("round-diff");
    let body = fixture.body(BODY);
    let out = fixture.round(&["--diff", "--body", body.to_str().unwrap()]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(last(&out), "PASS");
    assert!(out.stdout.contains("\nstore: "), "{}", out.stdout);
    assert!(out.stdout.contains("\ndiff: 7 lines, "), "{}", out.stdout);
    assert!(out.stdout.contains("\n+++ b/b.txt\n"), "{}", out.stdout);
    assert!(out.stdout.contains("\n+fine\n"), "{}", out.stdout);
    assert!(!fixture.work.join("logs").exists());
}

#[test]
fn a_long_diff_is_not_shown_and_its_log_holds_all_of_it() {
    let fixture = Fixture::new("round-diff-long");
    let long = format!("{}the last line\n", "a line of the file\n".repeat(900));
    fixture.commit("long.txt", &long, "Agent-Session: w-1");
    let out = fixture.round(&["--diff"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let header = out
        .stdout
        .lines()
        .find(|line| line.starts_with("diff: "))
        .expect("a diff line");
    assert!(header.contains("NOT SHOWN"), "{header}");
    assert!(
        !out.stdout.contains("+a line of the file"),
        "{}",
        out.stdout
    );
    let head = common::git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);
    let name = format!("audit-diff-{}.diff", &head[..7]);
    let log = fixture.work.join("logs").join(name);
    assert!(header.contains(log.to_str().unwrap()), "{header}");
    let text = std::fs::read_to_string(&log).expect("read the log");
    assert!(text.ends_with("+the last line\n"), "{text}");
    let lines = text.lines().count();
    let size = format!("diff: {lines} lines, {} bytes,", text.len());
    assert!(header.starts_with(&size), "{header}");
}

#[test]
fn a_diff_hides_no_character_no_deletion_and_no_file_an_attribute_names() {
    let fixture = Fixture::new("round-diff-hidden");
    git(&fixture.tree, &["rm", "-q", "a.txt"]);
    write(&fixture.tree.join(".gitattributes"), "* -diff\n");
    fixture.commit("c.txt", "x\u{202e}y\u{200b}z\0\r\n", "Agent-Session: w-1");
    let out = fixture.round(&["--diff"]);
    assert!(out.stdout.contains("\n-a\n"), "{}", out.stdout);
    let shown = r"+x\u202ey\u200bz\u0000\u000d";
    assert!(out.stdout.contains(shown), "{}", out.stdout);
}

#[test]
fn a_diff_is_shown_up_to_14_000_bytes_as_escaped_and_not_one_past() {
    let fixture = Fixture::new("round-diff-limit");
    let round = |line: String| {
        fixture.commit("c.txt", &format!("{line}\n"), "Agent-Session: w-1");
        fixture.round(&["--diff"])
    };
    let size = |out: &Output| -> usize {
        let header = out.stdout.lines().find(|line| line.starts_with("diff: "));
        let bytes = header.and_then(|line| line.split(", ").nth(1));
        let number = bytes.and_then(|text| text.split(' ').next());
        number.and_then(|n| n.parse().ok()).expect("a size")
    };
    let overhead = size(&round("x".into())) - 1;
    let at = round("x".repeat(14_000 - overhead));
    assert_eq!(size(&at), 14_000);
    assert!(!at.stdout.contains("NOT SHOWN"), "{}", at.stdout);
    let past = round("x".repeat(14_001 - overhead));
    assert!(past.stdout.contains("NOT SHOWN"), "{}", past.stdout);
    // About 3,000 bytes as git prints them, 18,000 as shown.
    let tabs = round("\t".repeat(3_000));
    assert!(tabs.stdout.contains("NOT SHOWN"), "{}", tabs.stdout);
}

#[test]
fn a_diff_shows_a_gitlink_whatever_the_git_config_says() {
    let fixture = Fixture::new("round-diff-gitlink");
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let link = format!("160000,{sha},sub");
    git(
        &fixture.tree,
        &["update-index", "--add", "--cacheinfo", &link],
    );
    git(
        &fixture.tree,
        &["commit", "-qm", "gitlink", "-m", "Agent-Session: w-1"],
    );
    let config = fixture.tmp.path().join("gitconfig");
    write(
        &config,
        "[diff]\n\tsubmodule = log\n\tignoreSubmodules = all\n",
    );
    let mut command = fixture.command(&fixture.main);
    command.env("GIT_CONFIG_GLOBAL", &config);
    let out = run(command.args(["w-1", "--diff"]), "");
    let shown = format!("\n+Subproject commit {sha}\n");
    assert!(out.stdout.contains(&shown), "{}", out.text());
}

#[test]
fn a_diff_log_that_cannot_be_written_stops_the_round() {
    let fixture = Fixture::new("round-diff-log");
    fixture.commit("long.txt", &"a line\n".repeat(3000), "Agent-Session: w-1");
    std::fs::create_dir_all(&fixture.work).expect("create the state directory");
    write(&fixture.work.join("logs"), "a file\n");
    let out = fixture.round(&["--diff"]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(!out.stdout.contains("PASS"), "{}", out.stdout);
}

#[test]
fn a_linked_diff_log_is_not_written_through() {
    let fixture = Fixture::new("round-diff-log-link");
    fixture.commit("long.txt", &"a line\n".repeat(3000), "Agent-Session: w-1");
    let head = common::git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);
    let logs = fixture.work.join("logs");
    std::fs::create_dir_all(&logs).expect("create the log directory");
    let victim = fixture.work.join("victim");
    write(&victim, "kept\n");
    let log = logs.join(format!("audit-diff-{}.diff", &head[..7]));
    std::os::unix::fs::symlink(&victim, log).expect("plant the link");
    let out = fixture.round(&["--diff"]);
    assert_eq!(out.code, 2, "{}", out.text());
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "kept\n");
}

#[test]
fn a_diff_git_fails_to_print_stops_the_round() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("round-diff-git-fails");
    let bin = fixture.tmp.path().join("bin");
    common::writing_executable(|| {
        let shim = bin.join("git");
        write(
            &shim,
            "#!/bin/sh\nfor a; do [ \"$a\" = -U3 ] && exit 1; done\nPATH=\"$REAL_PATH\" exec git \"$@\"\n",
        );
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    let path = std::env::var("PATH").expect("PATH");
    let mut command = fixture.command(&fixture.main);
    command
        .env("REAL_PATH", &path)
        .env("PATH", format!("{}:{path}", bin.display()));
    let out = run(command.args(["w-1", "--diff"]), "");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(
        out.stderr.contains("could not read the range"),
        "{}",
        out.text()
    );
}

#[test]
fn a_repeated_diff_flag_is_refused() {
    let fixture = Fixture::new("round-diff-twice");
    let out = fixture.round(&["--diff", "--diff"]);
    assert_eq!(out.code, 2, "{}", out.text());
}
