mod common;

use common::{
    executable, git, git_command, git_stdout, hook, planted_submodule, run, write, Output, TempDir,
};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

const BRANCH: &str = "feature/issue-1";

/// A checkout `main` whose worktree `.worktrees/issue-1` has one commit of its own, while
/// origin's trunk has moved one commit on from where both started.
struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    tree: PathBuf,
    origin: PathBuf,
    /// Another clone of origin, which moves its trunk without the main checkout knowing.
    other: PathBuf,
}

impl Fixture {
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let (main, origin, other) = (
            root.join("main"),
            root.join("origin.git"),
            root.join("other"),
        );
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&root, &["init", "-q", "-b", "main", "main"]);
        git(&main, &["config", "user.name", "t"]);
        git(&main, &["config", "user.email", "t@t"]);
        let url = origin.display().to_string();
        git(&main, &["remote", "add", "origin", &url]);
        write(&main.join(".gitignore"), ".worktrees/\n");
        write(&main.join(".claude/settings.json"), "{}\n");
        write(&main.join("f"), "a\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "a"]);
        git(&main, &["push", "-q", "origin", "main"]);
        let dir = ".worktrees/issue-1";
        git(&main, &["worktree", "add", "-q", "-b", BRANCH, dir]);
        let tree = main.join(dir);
        git(&root, &["clone", "-q", "origin.git", "other"]);
        let fixture = Fixture {
            tmp,
            main,
            tree,
            origin,
            other,
        };
        fixture.commit_in_tree("g", "worker\n");
        git(&fixture.tree, &["push", "-q", "origin", BRANCH]);
        fixture.move_trunk("h", "trunk\n");
        fixture
    }

    fn commit_in_tree(&self, file: &str, text: &str) {
        commit(&self.tree, file, text);
    }

    /// Commit `file` on origin's trunk and return the new tip.
    fn move_trunk(&self, file: &str, text: &str) -> String {
        commit(&self.other, file, text);
        git(&self.other, &["push", "-q", "origin", "main"]);
        git_stdout(&self.other, &["rev-parse", "HEAD"])
    }

    fn merge_from(&self, dir: &Path, worker: &str) -> Output {
        let mut command = hook("worker-merge");
        command
            .arg(worker)
            .current_dir(dir)
            .env("AGENT_WORK", self.tmp.path().join("work"));
        run(&mut command, "")
    }

    fn merge(&self) -> Output {
        self.merge_from(&self.main, "w-1")
    }

    fn head(&self) -> String {
        git_stdout(&self.tree, &["rev-parse", "HEAD"])
    }

    fn origin_refs(&self) -> String {
        git_stdout(&self.origin, &["for-each-ref"])
    }

    /// Assert the command refuses for `reason` and moves neither the branch nor the trunk.
    fn assert_refused(&self, reason: &str) {
        let refs = git_stdout(&self.main, &["for-each-ref", "refs/heads"]);
        let out = self.merge();
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(
            out.stderr.contains(reason),
            "want {reason:?}: {}",
            out.stderr
        );
        assert_eq!(
            git_stdout(&self.main, &["for-each-ref", "refs/heads"]),
            refs
        );
        assert!(!self.tree.join("h").exists(), "the trunk's file arrived");
    }
}

fn commit(dir: &Path, file: &str, text: &str) {
    write(&dir.join(file), text);
    git(dir, &["add", "-f", file]);
    git(dir, &["commit", "-qm", file]);
}

#[test]
fn merges_origin_s_trunk_with_the_session_trailer_and_pushes_nothing() {
    let fixture = Fixture::new("merge-clean");
    let refs = fixture.origin_refs();
    let before = fixture.head();
    let tip = git_stdout(&fixture.origin, &["rev-parse", "main"]);
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        git_stdout(&fixture.tree, &["log", "-1", "--format=%P"]),
        format!("{before} {tip}")
    );
    let trailer = "--format=%(trailers:key=Agent-Session,valueonly)";
    assert_eq!(
        git_stdout(&fixture.tree, &["log", "-1", trailer]).trim(),
        "w-1"
    );
    assert!(out.stdout.contains(&fixture.head()), "{}", out.stdout);
    assert_eq!(git_stdout(&fixture.tree, &["status", "--porcelain"]), "");
    assert_eq!(fixture.origin_refs(), refs);
}

#[test]
fn refuses_a_branch_it_cannot_copy_into_the_lead_s_store() {
    let fixture = Fixture::new("merge-uncopied");
    let blob = git_stdout(&fixture.tree, &["rev-parse", "HEAD:g"]);
    let (fan, rest) = blob.split_at(2);
    let object = fixture.main.join(".git/objects").join(fan).join(rest);
    fs::remove_file(object).expect("remove the blob");
    fixture.assert_refused("into the lead's store");
}

#[test]
fn says_so_when_the_branch_already_holds_the_trunk() {
    let fixture = Fixture::new("merge-current");
    assert_eq!(fixture.merge().code, 0);
    let head = fixture.head();
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.contains("already holds"), "{}", out.stdout);
    assert_eq!(fixture.head(), head);
}

#[test]
fn leaves_a_conflict_for_the_worker() {
    let fixture = Fixture::new("merge-conflict");
    fixture.commit_in_tree("h", "worker\n");
    let before = fixture.head();
    let refs = fixture.origin_refs();
    let out = fixture.merge();
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stdout.contains("conflicts: h"), "{}", out.stdout);
    assert_eq!(fixture.head(), before);
    git_stdout(&fixture.tree, &["rev-parse", "MERGE_HEAD"]);
    let text = fs::read_to_string(fixture.tree.join("h")).expect("the conflicted file");
    assert!(text.contains("<<<<<<<"), "{text}");
    let message = git_stdout(&fixture.tree, &["rev-parse", "--git-path", "MERGE_MSG"]);
    let message = fs::read_to_string(message).expect("the merge message");
    assert!(message.contains("Agent-Session: w-1"), "{message}");
    assert_eq!(fixture.origin_refs(), refs);
}

#[test]
fn merges_the_trunk_origin_has_not_the_tracking_ref() {
    let fixture = Fixture::new("merge-moved-ref");
    let planted = fixture.head();
    git(
        &fixture.main,
        &["update-ref", "refs/remotes/origin/main", &planted],
    );
    let tip = git_stdout(&fixture.origin, &["rev-parse", "main"]);
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(git_stdout(&fixture.tree, &["rev-parse", "HEAD^2"]), tip);
}

#[test]
fn runs_no_hook_of_the_repository() {
    let fixture = Fixture::new("merge-hook");
    let marker = fixture.tmp.path().join("ran");
    let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
    for hook in ["pre-merge-commit", "commit-msg", "post-merge"] {
        executable(&fixture.main.join(".git/hooks").join(hook), &script);
    }
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!marker.exists(), "a hook ran");
}

#[test]
fn applies_no_recorded_resolution() {
    let fixture = Fixture::new("merge-rerere");
    fixture.commit_in_tree("h", "worker\n");
    git(&fixture.main, &["config", "rerere.enabled", "true"]);
    git(&fixture.main, &["config", "rerere.autoupdate", "true"]);
    // Record a resolution of this very conflict, as a worker that writes rr-cache can.
    git(&fixture.tree, &["fetch", "-q", "origin", "main"]);
    let merged = run(
        git_command(&fixture.tree).args(["merge", "-q", "FETCH_HEAD"]),
        "",
    );
    assert_ne!(merged.code, 0, "the merge did not conflict");
    write(&fixture.tree.join("h"), "planted\n");
    git(&fixture.tree, &["commit", "-qam", "resolve"]);
    git(&fixture.tree, &["reset", "-q", "--hard", "HEAD~1"]);
    let out = fixture.merge();
    assert_eq!(out.code, 1, "{}", out.text());
    let text = fs::read_to_string(fixture.tree.join("h")).expect("the conflicted file");
    assert!(text.contains("<<<<<<<"), "{text}");
}

#[test]
fn refuses_an_uncommitted_change() {
    let fixture = Fixture::new("merge-dirty");
    write(&fixture.tree.join("g"), "edited\n");
    fixture.assert_refused("uncommitted");
}

#[test]
fn refuses_an_untracked_file() {
    let fixture = Fixture::new("merge-untracked");
    write(&fixture.tree.join("new"), "x\n");
    fixture.assert_refused("uncommitted");
}

#[test]
fn keeps_an_ignored_file_the_trunk_would_overwrite() {
    let fixture = Fixture::new("merge-ignored");
    fixture.commit_in_tree(".gitignore", "kept\n");
    write(&fixture.tree.join("kept"), "mine\n");
    commit(&fixture.other, "kept", "trunk's\n");
    git(&fixture.other, &["push", "-q", "origin", "main"]);
    let out = fixture.merge();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(
        out.stderr
            .contains("would overwrite files git does not track: kept"),
        "{}",
        out.stderr
    );
    let text = fs::read_to_string(fixture.tree.join("kept")).expect("the ignored file");
    assert_eq!(text, "mine\n");
}

#[test]
fn leaves_alone_an_ignored_file_the_branch_stopped_tracking() {
    let fixture = Fixture::new("merge-untracked-on-purpose");
    git(&fixture.tree, &["rm", "-q", "--cached", "f"]);
    fixture.commit_in_tree(".gitignore", "f\n");
    write(&fixture.tree.join("f"), "rebuilt\n");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    let text = fs::read_to_string(fixture.tree.join("f")).expect("the ignored file");
    assert_eq!(text, "rebuilt\n");
}

#[test]
fn runs_no_config_of_a_nested_repository_while_listing_conflicts() {
    let fixture = Fixture::new("merge-submodule");
    planted_submodule(&fixture.tree);
    git(&fixture.tree, &["commit", "-qm", "gitlink"]);
    fixture.commit_in_tree("h", "worker\n");
    // A filter, not core.fsmonitor: git hands the command's config overrides on to the nested
    // repository, and none of them reaches a filter.
    let sub = fixture.tree.join("sub");
    let marker = fixture.tmp.path().join("filter-ran");
    let script = fixture.tmp.path().join("filter.sh");
    let body = format!("#!/bin/sh\ntouch '{}'\ncat\n", marker.display());
    executable(&script, &body);
    let command = script.to_str().expect("a utf-8 path");
    git(&sub, &["config", "filter.planted.clean", command]);
    write(&sub.join(".git/info/attributes"), "f filter=planted\n");
    // git filters a file only when its stat differs from the index's.
    let touch = |seconds| {
        fs::File::options()
            .write(true)
            .open(sub.join("f"))
            .and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
            .expect("date the nested file");
    };
    touch(946_684_800);
    git(&fixture.tree, &["diff", "HEAD", "--name-only"]);
    assert!(marker.exists(), "the planted filter did not run");
    fs::remove_file(&marker).expect("reset the marker");
    touch(978_307_200);
    let out = fixture.merge();
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(!marker.exists(), "the nested filter ran");
}

#[test]
fn adds_no_shortlog_after_the_trailer() {
    let fixture = Fixture::new("merge-log");
    git(&fixture.main, &["config", "merge.log", "true"]);
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    let trailer = "--format=%(trailers:key=Agent-Session,valueonly)";
    assert_eq!(
        git_stdout(&fixture.tree, &["log", "-1", trailer]).trim(),
        "w-1"
    );
}

/// Commit `from` on the trunk and merge it into the branch, then move it to `to` on the trunk.
fn trunk_renames_after_the_fork(fixture: &Fixture, from: &str, to: &str) {
    fixture.move_trunk(from, "one\ntwo\nthree\nfour\nfive\n");
    assert_eq!(fixture.merge().code, 0);
    let target = fixture.other.join(to);
    fs::create_dir_all(target.parent().expect("a parent directory")).expect("create parents");
    git(&fixture.other, &["mv", from, to]);
    git(&fixture.other, &["commit", "-qm", "move"]);
    git(&fixture.other, &["push", "-q", "origin", "main"]);
}

#[test]
fn keeps_a_branch_edit_out_of_a_file_the_trunk_renames_into_claude() {
    let fixture = Fixture::new("merge-rename");
    let to = ".claude/hooks/tool.sh";
    trunk_renames_after_the_fork(&fixture, "scripts/tool.sh", to);
    fixture.commit_in_tree("scripts/tool.sh", "one\ntwo\nthree\nfour\nfive\nplanted\n");
    let out = fixture.merge();
    assert_eq!(out.code, 1, "{}", out.text());
    let text = fs::read_to_string(fixture.tree.join(to)).expect("the renamed file");
    assert_eq!(text, "one\ntwo\nthree\nfour\nfive\n");
}

#[test]
fn keeps_a_branch_file_out_of_a_directory_the_trunk_renames_into_claude() {
    let fixture = Fixture::new("merge-dir-rename");
    trunk_renames_after_the_fork(&fixture, "tool/a", ".claude/skills/tool/a");
    fixture.commit_in_tree("tool/planted", "planted\n");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!fixture.tree.join(".claude/skills/tool/planted").exists());
}

#[test]
fn refuses_a_head_on_another_branch() {
    let fixture = Fixture::new("merge-head");
    git(&fixture.tree, &["checkout", "-q", "-b", "other"]);
    fixture.assert_refused("HEAD");
}

#[test]
fn refuses_a_branch_that_points_at_another_ref() {
    let fixture = Fixture::new("merge-symref");
    // A merge on this branch would move the checkout's own main.
    git(
        &fixture.main,
        &[
            "symbolic-ref",
            &format!("refs/heads/{BRANCH}"),
            "refs/heads/main",
        ],
    );
    fixture.assert_refused("HEAD");
}

#[test]
fn refuses_a_merge_in_progress() {
    let fixture = Fixture::new("merge-progress");
    git(
        &fixture.tree,
        &[
            "merge",
            "-q",
            "--no-commit",
            "--no-ff",
            "-s",
            "ours",
            "main",
        ],
    );
    let admin = fixture.main.join(".git/worktrees/issue-1");
    write(&admin.join("MERGE_HEAD"), &format!("{}\n", fixture.head()));
    fixture.assert_refused("in progress");
}

#[test]
fn refuses_a_link_where_git_writes() {
    // git would write through each of these into any file the lead can write.
    for (i, path) in [
        "worktrees/issue-1/MERGE_MSG",
        "worktrees/issue-1/ORIG_HEAD",
        "worktrees/issue-1/logs/HEAD",
        "logs/refs/heads/feature/issue-1",
        "logs/refs/heads/feature",
    ]
    .into_iter()
    .enumerate()
    {
        let fixture = Fixture::new(&format!("merge-link-{i}"));
        let at = fixture.main.join(".git").join(path);
        let aside = fixture.tmp.path().join("aside");
        if at.exists() {
            fs::rename(&at, &aside).expect("move the real entry aside");
        } else {
            write(&aside, "kept\n");
        }
        symlink(&aside, &at).expect("plant the link");
        fixture.assert_refused("link");
    }
}

#[test]
fn refuses_a_worktree_whose_git_file_names_another_repository() {
    let fixture = Fixture::new("merge-gitfile");
    let elsewhere = fixture.tmp.path().join("elsewhere");
    write(
        &fixture.tree.join(".git"),
        &format!("gitdir: {}\n", elsewhere.display()),
    );
    let out = fixture.merge();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("does not point at"), "{}", out.stderr);
}

#[test]
fn refuses_to_run_inside_a_worktree() {
    let fixture = Fixture::new("merge-inside");
    let out = fixture.merge_from(&fixture.tree, "w-1");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("main checkout"), "{}", out.stderr);
}

#[test]
fn refuses_to_run_in_a_worker_session() {
    let fixture = Fixture::new("merge-worker");
    let mut command = hook("worker-merge");
    command
        .arg("w-1")
        .current_dir(&fixture.main)
        .env("AGENT_WORKER", "w-1");
    let out = run(&mut command, "");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("worker session"), "{}", out.stderr);
}

#[test]
fn refuses_an_issue_with_no_worktree_or_two() {
    let fixture = Fixture::new("merge-which");
    let out = fixture.merge_from(&fixture.main, "w-2");
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("no worktree"), "{}", out.stderr);
    fs::create_dir(fixture.main.join(".worktrees/issue-1-again")).expect("a second worktree");
    fixture.assert_refused("several worktrees");
}

#[test]
fn refuses_a_claude_change_that_is_not_on_disk() {
    let fixture = Fixture::new("merge-claude");
    let file = ".claude/settings.json";
    fixture.commit_in_tree(file, "{\"planted\": true}\n");
    // The index hides the file from status, as a worker that writes it can.
    git(&fixture.tree, &["update-index", "--assume-unchanged", file]);
    write(&fixture.tree.join(file), "{}\n");
    fixture.assert_refused(file);
}

#[test]
fn refuses_a_claude_change_whatever_its_case() {
    let fixture = Fixture::new("merge-claude-case");
    let file = ".Claude/planted.json";
    let blob = git_stdout(&fixture.tree, &["rev-parse", "HEAD:g"]);
    // Through the index alone: a macOS disk would fold the name into .claude/.
    let entry = format!("100644,{blob},{file}");
    git(
        &fixture.tree,
        &["update-index", "--add", "--cacheinfo", &entry],
    );
    git(&fixture.tree, &["commit", "-qm", "case"]);
    git(&fixture.tree, &["update-index", "--assume-unchanged", file]);
    fixture.assert_refused(file);
}

#[test]
fn starts_no_maintenance_after_the_merge() {
    let fixture = Fixture::new("merge-maintenance");
    let trace = fixture.tmp.path().join("trace");
    let mut command = hook("worker-merge");
    command
        .arg("w-1")
        .current_dir(&fixture.main)
        .env("AGENT_WORK", fixture.tmp.path().join("work"))
        .env("GIT_TRACE", &trace);
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let trace = fs::read_to_string(trace).expect("read git's trace");
    assert!(trace.contains("--no-overwrite-ignore"), "{trace}");
    assert!(!trace.contains("maintenance run"), "{trace}");
    assert!(!trace.contains("gc --auto"), "{trace}");
}

#[test]
fn leaves_nothing_merged_when_the_merge_commit_fails() {
    let fixture = Fixture::new("merge-unsigned");
    git(&fixture.main, &["config", "commit.gpgSign", "true"]);
    git(&fixture.main, &["config", "gpg.program", "false"]);
    fixture.assert_refused("the merge failed");
    assert_eq!(git_stdout(&fixture.tree, &["status", "--porcelain"]), "");
    let started = git_stdout(&fixture.tree, &["rev-parse", "--git-path", "MERGE_HEAD"]);
    assert!(!fixture.tree.join(started).exists(), "a merge is left open");
}

#[test]
fn refuses_a_claude_file_the_branch_deleted_that_is_still_on_disk() {
    let fixture = Fixture::new("merge-claude-gone");
    let file = ".claude/settings.json";
    git(&fixture.tree, &["rm", "-q", "--cached", file]);
    git(&fixture.tree, &["commit", "-qm", "rm"]);
    write(
        &fixture.main.join(".git/info/exclude"),
        &format!("{file}\n"),
    );
    fixture.assert_refused(file);
}

#[test]
fn refuses_a_claude_file_whose_mode_is_not_on_disk() {
    let fixture = Fixture::new("merge-claude-mode");
    let file = ".claude/settings.json";
    git(&fixture.tree, &["update-index", "--chmod=+x", file]);
    git(&fixture.tree, &["commit", "-qm", "mode"]);
    git(&fixture.tree, &["update-index", "--assume-unchanged", file]);
    let mode = fs::Permissions::from_mode(0o644);
    fs::set_permissions(fixture.tree.join(file), mode).expect("keep the old mode");
    fixture.assert_refused(file);
}

#[test]
fn merges_a_claude_change_that_is_installed() {
    let fixture = Fixture::new("merge-claude-installed");
    fixture.commit_in_tree(".claude/settings.json", "{\"copied\": true}\n");
    let out = fixture.merge();
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(fixture.tree.join("h").exists());
}
