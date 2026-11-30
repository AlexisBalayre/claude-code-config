mod common;

use common::{
    executable, find_git, git, git_command, git_stdout, hook, path_with, plant_commondir, run,
    write, LeadRepo, Output, WORKER,
};
use std::path::PathBuf;
use std::process::Command;

const BRANCH: &str = "feature/issue-1";

/// A checkout whose `feature/issue-1` holds one commit with the worker's trailer, and a
/// recorded request to push it.
struct Push {
    fixture: LeadRepo,
}

impl Push {
    fn new(test: &str) -> Push {
        let fixture = LeadRepo::new(test);
        git(&fixture.repo, &["checkout", "-q", BRANCH]);
        let trailer = format!("g\n\nAgent-Session: {WORKER}");
        git(&fixture.repo, &["commit", "-q", "--amend", "-m", &trailer]);
        git(&fixture.repo, &["checkout", "-q", "main"]);
        write(
            &fixture.repo.join(".claude/project.env"),
            "FROZEN_PATHS_REGEX=\"^frozen/\"\n",
        );
        Push { fixture }
    }

    /// Commit `path` on the pushed branch, with `message`.
    fn commit(&self, path: &str, message: &str) {
        let repo = &self.fixture.repo;
        git(repo, &["checkout", "-q", BRANCH]);
        write(&repo.join(path), message);
        git(repo, &["add", path]);
        git(repo, &["commit", "-qm", message]);
        git(repo, &["checkout", "-q", "main"]);
    }

    fn signed(&self, path: &str) {
        self.commit(path, &format!("{path}\n\nAgent-Session: {WORKER}"));
    }

    /// Commit `path` on the trunk and push it.
    fn trunk_moves(&self, path: &str) {
        let repo = &self.fixture.repo;
        write(&repo.join(path), "trunk\n");
        git(repo, &["add", path]);
        git(repo, &["commit", "-qm", "trunk"]);
        git(repo, &["push", "-q", "origin", "main"]);
    }

    /// Move the trunk from another clone, `other`, so the check has to fetch its new tip.
    /// Returns that clone and the tip.
    fn trunk_moves_elsewhere(&self) -> (PathBuf, String) {
        let tmp = self.fixture.tmp.path();
        git(tmp, &["clone", "-q", "origin.git", "other"]);
        let other = tmp.join("other");
        git(&other, &["commit", "-q", "--allow-empty", "-m", "trunk"]);
        git(&other, &["push", "-q", "origin", "main"]);
        let tip = git_stdout(&other, &["rev-parse", "HEAD"]);
        (other, tip)
    }

    fn state(&self, file: &str) -> PathBuf {
        self.fixture.tmp.path().join("work").join(file)
    }

    fn head(&self) -> String {
        git_stdout(&self.fixture.repo, &["rev-parse", BRANCH])
    }

    /// Record a request for `command` at `head` and return the `grant allow` call on it.
    fn grant(&self, command: &str, head: &str) -> Command {
        let id = "a".repeat(64);
        let mut record = serde_json::json!({
            "id": id,
            "worker": WORKER,
            "tool": "Bash",
            "input": {"command": command},
        });
        // The hook leaves the key out when it read no commit.
        if !head.is_empty() {
            record["head"] = head.into();
        }
        write(
            &self.state(&format!("requests/{id}.json")),
            &record.to_string(),
        );
        let mut grant = hook("grant");
        grant
            .args(["allow", &id])
            .current_dir(&self.fixture.repo)
            .env("AGENT_WORK", self.state(""));
        grant
    }

    fn allow_call(&self, command: &str, head: &str, allow_list: Option<&str>) -> Output {
        let mut grant = self.grant(command, head);
        if let Some(list) = allow_list {
            let file = self.fixture.tmp.path().join("allowed");
            write(&file, list);
            grant.env("AGENT_FROZEN_ALLOW", file);
        }
        run(&mut grant, "")
    }

    fn allow(&self) -> Output {
        self.allow_call(&format!("git push origin {BRANCH}"), &self.head(), None)
    }

    fn assert_refused(&self, out: &Output, reason: &str) {
        let id = "a".repeat(64);
        assert_eq!(out.code, 1, "{}", out.text());
        assert!(out.stderr.contains(reason), "{}", out.stderr);
        assert!(!self.state(&format!("grants/{id}")).exists());
        assert!(!self.state("grants.log").exists());
        assert!(self.state(&format!("requests/{id}.json")).is_file());
    }

    fn assert_granted(&self, out: &Output) {
        assert_eq!(out.code, 0, "{}", out.text());
        assert!(self.state(&format!("grants/{}", "a".repeat(64))).is_file());
    }

    /// Put an unsigned commit under a signed one, apply `plant` to both ids, and assert that
    /// plain git no longer lists the unsigned commit and `grant allow` still refuses it.
    fn assert_plant_does_not_hide_a_commit(&self, plant: impl Fn(&str, &str)) {
        self.commit("i", "i");
        let unsigned = self.head();
        self.signed("j");
        plant(&unsigned, &self.head());
        let range = format!("main..{BRANCH}");
        let listed = git_stdout(&self.fixture.repo, &["log", "--format=%H", &range]);
        assert!(!listed.contains(&unsigned), "{listed}");
        let reason = format!("trailer on {}\n", &unsigned[..7]);
        self.assert_refused(&self.allow(), &reason);
    }
}

#[test]
fn allows_a_push_that_passes_every_check() {
    let push = Push::new("grant-push-pass");
    push.trunk_moves("h");
    push.assert_granted(&push.allow());
}

#[test]
fn refuses_a_new_commit_without_the_trailer() {
    let push = Push::new("grant-push-unsigned");
    push.commit("i", "i");
    let unsigned = push.head()[..7].to_owned();
    push.signed("j");
    let out = push.allow();
    push.assert_refused(
        &out,
        &format!("no 'Agent-Session: {WORKER}' trailer on {unsigned}\n"),
    );
}

#[test]
fn refuses_a_push_when_origin_has_no_trunk_branch() {
    let push = Push::new("grant-push-no-trunk");
    write(
        &push.fixture.repo.join(".claude/project.env"),
        "GIT_TRUNK=absent\n",
    );
    push.assert_refused(&push.allow(), "origin has no absent branch");
}

#[test]
fn a_planted_replace_ref_does_not_sign_a_commit() {
    let push = Push::new("grant-push-replace");
    push.commit("i", "i");
    let unsigned = push.head();
    let repo = &push.fixture.repo;
    // The same commit with the worker's trailer, read in the unsigned one's place.
    let (tree, parent) = (format!("{unsigned}^{{tree}}"), format!("{unsigned}^"));
    let message = format!("i\n\nAgent-Session: {WORKER}");
    let twin = git_stdout(
        repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit-tree",
            &tree,
            "-p",
            &parent,
            "-m",
            &message,
        ],
    );
    git(repo, &["replace", &unsigned, &twin]);
    let plain = git_stdout(repo, &["log", "-1", "--format=%B", &unsigned]);
    assert!(plain.contains(WORKER), "{plain}");
    let reason = format!("trailer on {}\n", &unsigned[..7]);
    push.assert_refused(&push.allow(), &reason);
}

#[test]
fn a_planted_graft_does_not_hide_an_unsigned_commit() {
    let push = Push::new("grant-push-graft");
    push.assert_plant_does_not_hide_a_commit(|unsigned, head| {
        let repo = &push.fixture.repo;
        let below = git_stdout(repo, &["rev-parse", &format!("{unsigned}^")]);
        write(&repo.join(".git/info/grafts"), &format!("{head} {below}\n"));
    });
}

#[test]
fn a_planted_shallow_file_does_not_hide_an_unsigned_commit() {
    let push = Push::new("grant-push-shallow");
    push.assert_plant_does_not_hide_a_commit(|_, head| {
        write(
            &push.fixture.repo.join(".git/shallow"),
            &format!("{head}\n"),
        );
    });
}

#[test]
fn allows_a_push_when_only_the_trunk_changed_a_frozen_path() {
    let push = Push::new("grant-push-frozen-trunk");
    push.trunk_moves("frozen/t");
    push.assert_granted(&push.allow());
}

#[test]
fn refuses_another_session_s_trailer() {
    let push = Push::new("grant-push-other-session");
    push.commit("i", "i\n\nAgent-Session: w-999");
    push.assert_refused(&push.allow(), "trailer on");
}

#[test]
fn refuses_a_merge_commit_without_the_trailer() {
    let push = Push::new("grant-push-unsigned-merge");
    push.trunk_moves("h");
    let repo = &push.fixture.repo;
    git(repo, &["checkout", "-q", BRANCH]);
    git(repo, &["merge", "-q", "--no-ff", "-m", "merge", "main"]);
    git(repo, &["checkout", "-q", "main"]);
    push.assert_refused(&push.allow(), "trailer on");
}

#[test]
fn leaves_a_commit_origin_s_branch_holds_unchecked() {
    let push = Push::new("grant-push-published");
    push.commit("i", "i");
    git(&push.fixture.repo, &["push", "-q", "origin", BRANCH]);
    push.signed("j");
    push.assert_granted(&push.allow());
}

#[test]
fn checks_every_commit_above_the_trunk_for_another_remote() {
    let push = Push::new("grant-push-fork");
    push.commit("i", "i");
    git(&push.fixture.repo, &["push", "-q", "origin", BRANCH]);
    let out = push.allow_call(&format!("git push fork {BRANCH}"), &push.head(), None);
    push.assert_refused(&out, "trailer on");
}

#[test]
fn refuses_a_branch_that_conflicts_with_origin_s_trunk() {
    let push = Push::new("grant-push-conflict");
    push.trunk_moves("g");
    // The tracking ref a worker could rewind: the check reads the tip from origin.
    git(
        &push.fixture.repo,
        &["update-ref", "refs/remotes/origin/main", "HEAD~1"],
    );
    push.assert_refused(&push.allow(), "it conflicts with origin/main on g");
}

#[test]
fn refuses_a_changed_frozen_path() {
    let push = Push::new("grant-push-frozen");
    push.signed("Frozen/key");
    push.assert_refused(&push.allow(), "frozen paths");
}

#[test]
fn allows_a_frozen_path_the_allow_list_names_for_the_branch() {
    let push = Push::new("grant-push-frozen-allowed");
    push.signed("frozen/key");
    let command = format!("git push origin {BRANCH}");
    let other = push.allow_call(&command, &push.head(), Some("feature/other frozen/key\n"));
    push.assert_refused(&other, "frozen/key");
    let line = format!("{BRANCH} frozen/key\n");
    push.assert_granted(&push.allow_call(&command, &push.head(), Some(&line)));
}

#[test]
fn refuses_a_push_of_a_commit_the_repository_lacks() {
    let push = Push::new("grant-push-missing");
    let command = format!("git push origin {BRANCH}");
    let out = push.allow_call(&command, &"1".repeat(40), None);
    push.assert_refused(&out, "has no commit");
}

#[test]
fn refuses_a_push_recorded_with_no_head() {
    let push = Push::new("grant-push-no-head");
    let out = push.allow_call(&format!("git push origin {BRANCH}"), "", None);
    push.assert_refused(&out, "no head");
}

#[test]
fn refuses_when_origin_cannot_be_read() {
    let push = Push::new("grant-push-no-origin");
    git(
        &push.fixture.repo,
        &["remote", "set-url", "origin", "/nowhere"],
    );
    push.assert_refused(&push.allow(), "ls-remote origin main failed");
}

#[test]
fn removes_its_scratch_git_directory() {
    let push = Push::new("grant-push-scratch");
    push.assert_granted(&push.allow());
    let left: Vec<_> = std::fs::read_dir(push.state(""))
        .expect("the state directory")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("pinned."))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn refuses_when_a_planted_commondir_names_another_repository() {
    let push = Push::new("grant-push-commondir");
    plant_commondir(&push.fixture.repo);
    push.assert_refused(&push.allow(), "commondir");
}

#[test]
fn a_commondir_planted_mid_run_does_not_redirect_the_remote_read() {
    let push = Push::new("grant-push-late-commondir");
    let repo = &push.fixture.repo;
    let parent = repo.parent().expect("a parent directory");
    // A second origin whose trunk has not moved, so the branch merges onto it cleanly.
    let other = parent.join("other.git").display().to_string();
    git(parent, &["init", "-q", "--bare", "-b", "main", "other.git"]);
    git(repo, &["push", "-q", &other, "main"]);
    let old = git_stdout(repo, &["rev-parse", "main"]);
    push.trunk_moves("g");
    // The copy whose config names it, set aside until the scratch directory is made: planted
    // any earlier, the check at the start would stop the run.
    plant_commondir(repo);
    let (commondir, staged) = (repo.join(".git/commondir"), parent.join("staged-commondir"));
    std::fs::rename(&commondir, &staged).expect("set the commondir file aside");
    let config = parent.join("planted.git/config").display().to_string();
    git(
        repo,
        &["config", "-f", &config, "remote.origin.url", &other],
    );
    let wrapper_dir = parent.join("plant");
    executable(
        &wrapper_dir.join("git"),
        &format!(
            "#!/bin/sh\n'{git}' \"$@\"\ncode=$?\ncase \" $* \" in *' init '*) mv '{staged}' '{commondir}' ;; esac\nexit $code\n",
            git = find_git().display(),
            staged = staged.display(),
            commondir = commondir.display(),
        ),
    );
    let command = format!("git push origin {BRANCH}");
    let out = run(
        push.grant(&command, &push.head())
            .env("PATH", path_with(&[&wrapper_dir])),
        "",
    );
    let listed = git_stdout(repo, &["ls-remote", "origin", "main"]);
    assert!(listed.starts_with(&old), "{}", out.text());
    push.assert_refused(&out, "it conflicts with origin/main on g");
}

#[test]
fn the_fetch_of_a_moved_trunk_writes_through_no_planted_symlink() {
    let push = Push::new("grant-push-fetch-writes");
    let (repo, tmp) = (&push.fixture.repo, push.fixture.tmp.path());
    push.trunk_moves_elsewhere();
    // Files of the lead's, outside the repository.
    let planted = ["FETCH_HEAD", "logs/refs/remotes/origin/main"].map(|name| {
        let sentinel = tmp.join(name.replace('/', "-"));
        write(&sentinel, "keep\n");
        let link = repo.join(".git").join(name);
        std::fs::create_dir_all(link.parent().expect("a parent directory"))
            .expect("create the link's directory");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&sentinel, &link).expect("plant a symlink");
        sentinel
    });
    let out = push.allow();
    push.assert_granted(&out);
    for sentinel in planted {
        let text = std::fs::read_to_string(&sentinel).expect("read the sentinel");
        assert_eq!(text, "keep\n", "{}: {}", sentinel.display(), out.text());
    }
}

#[test]
fn the_fetch_of_a_moved_trunk_brings_no_tag() {
    let push = Push::new("grant-push-fetch-tags");
    let repo = &push.fixture.repo;
    let (other, _) = push.trunk_moves_elsewhere();
    git(&other, &["tag", "v1"]);
    git(&other, &["push", "-q", "origin", "v1"]);
    git(repo, &["config", "remote.origin.tagOpt", "--tags"]);
    let out = push.allow();
    push.assert_granted(&out);
    assert_eq!(git_stdout(repo, &["tag"]), "", "{}", out.text());
}

#[test]
fn the_fetch_of_a_moved_trunk_enters_no_submodule() {
    let push = Push::new("grant-push-fetch-submodule");
    let (repo, tmp) = (&push.fixture.repo, push.fixture.tmp.path());
    // A nested repository whose own config names the command a fetch in it runs.
    let sub = repo.join("sub");
    git(repo, &["init", "-q", "sub"]);
    git(&sub, &["commit", "-q", "--allow-empty", "-m", "sub"]);
    git(repo, &["add", "sub"]);
    let (script, marker) = (tmp.join("sub-upload-pack"), tmp.join("sub-fetched"));
    executable(
        &script,
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    );
    let origin = tmp.join("origin.git").display().to_string();
    git(&sub, &["remote", "add", "origin", &origin]);
    let script = script.display().to_string();
    git(&sub, &["config", "remote.origin.uploadpack", &script]);
    git(repo, &["config", "fetch.recurseSubmodules", "true"]);
    // It fails in the nested repository, after it ran the command.
    let plain = ["fetch", "--quiet", "origin"];
    run(git_command(repo).args(plain), "");
    assert!(marker.exists(), "a plain fetch did not enter the submodule");
    std::fs::remove_file(&marker).expect("reset the marker");
    push.trunk_moves_elsewhere();
    let out = push.allow();
    push.assert_granted(&out);
    assert!(!marker.exists(), "{}", out.text());
}

#[test]
fn the_fetch_of_a_moved_trunk_starts_no_maintenance() {
    let push = Push::new("grant-push-fetch-maintenance");
    push.trunk_moves_elsewhere();
    // git's own log of the commands it runs, the processes it starts among them.
    let trace = push.fixture.tmp.path().join("trace");
    let command = format!("git push origin {BRANCH}");
    let mut grant = push.grant(&command, &push.head());
    let out = run(grant.env("GIT_TRACE2", &trace), "");
    push.assert_granted(&out);
    let trace = std::fs::read_to_string(&trace).expect("read the trace");
    assert!(trace.contains("--no-write-fetch-head"), "{trace}");
    assert!(!trace.contains("maintenance run"), "{trace}");
}

#[test]
fn the_fetch_of_a_moved_trunk_brings_its_objects_without_refs() {
    let push = Push::new("grant-push-fetch-objects");
    let repo = &push.fixture.repo;
    let tracked = ["rev-parse", "refs/remotes/origin/main"];
    let old = git_stdout(repo, &tracked);
    let (_, tip) = push.trunk_moves_elsewhere();
    let held = || run(git_command(repo).args(["cat-file", "-e", &tip]), "").code == 0;
    assert!(!held(), "the repository already holds {tip}");
    let out = push.allow();
    push.assert_granted(&out);
    assert!(held(), "{}", out.text());
    assert_eq!(git_stdout(repo, &tracked), old, "{}", out.text());
}
