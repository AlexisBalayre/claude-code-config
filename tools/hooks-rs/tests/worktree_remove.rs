mod common;

use common::{
    executable, git, git_command, git_stdout, hook, path_with, plant_commondir, run, write, Output,
    TempDir,
};
use std::path::{Path, PathBuf};

const OTHER_URL: &str = "git@github.com:other/repo.git";

struct Fixture {
    tmp: TempDir,
    clone: PathBuf,
    /// Origin's URL, which is also its push URL until a test splits them.
    url: String,
    plans: PathBuf,
}

impl Fixture {
    /// Build a checkout with a bare origin, a `gh` stub that lists no merged PR and a scratch HOME.
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let clone = tmp.path().join("clone");
        let url = tmp.path().join("origin.git").display().to_string();
        git(
            tmp.path(),
            &["init", "-q", "--bare", "-b", "main", "origin.git"],
        );
        git(tmp.path(), &["init", "-q", "-b", "main", "clone"]);
        git(&clone, &["remote", "add", "origin", &url]);
        write(&clone.join("f"), "a\n");
        git(&clone, &["add", "f"]);
        git(&clone, &["commit", "-qm", "a"]);
        git(&clone, &["push", "-q", "origin", "main"]);
        for dir in [clone.join(".worktrees"), tmp.path().join("home")] {
            std::fs::create_dir_all(dir).expect("create a fixture directory");
        }
        executable(&tmp.path().join("bin/gh"), "#!/bin/sh\nexit 0\n");
        let plans = tmp.path().join("plans");
        Fixture {
            tmp,
            clone,
            url,
            plans,
        }
    }

    /// Add the worktree `.worktrees/<name>` on `feature/<name>` and push its branch.
    fn worktree(&self, name: &str) {
        let (branch, dir) = (format!("feature/{name}"), format!(".worktrees/{name}"));
        git(&self.clone, &["worktree", "add", "-q", "-b", &branch, &dir]);
        git(&self.clone, &["push", "-q", "origin", &branch]);
    }

    /// Have `gh` list one merged PR whose head is the trunk's tip, where every fixture branch sits.
    fn merged_pr_ships_every_branch(&self) {
        let tip = git_stdout(&self.clone, &["rev-parse", "HEAD"]);
        executable(
            &self.tmp.path().join("bin/gh"),
            &format!("#!/bin/sh\necho {tip}\n"),
        );
    }

    fn command(&self, args: &[&str]) -> std::process::Command {
        let mut command = hook("worktree-remove");
        command
            .args(args)
            .current_dir(&self.clone)
            .env("PATH", path_with(&[&self.tmp.path().join("bin")]))
            .env("HOME", self.tmp.path().join("home"))
            .env("AGENT_APPROVED_PLANS", &self.plans);
        command
    }

    fn remove(&self, args: &[&str]) -> Output {
        run(&mut self.command(args), "")
    }

    fn has_branch(&self, branch: &str) -> bool {
        let head = format!("refs/heads/{branch}");
        run(
            git_command(&self.clone).args(["rev-parse", "-q", "--verify", &head]),
            "",
        )
        .code
            == 0
    }

    fn plan_lines(&self) -> Vec<String> {
        std::fs::read_to_string(&self.plans)
            .expect("read the approved-plans file")
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn find_git() -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("git"))
        .find(|candidate| candidate.is_file())
        .expect("git on PATH")
}

#[test]
fn deleting_a_pushed_branch_drops_only_its_own_plan_line() {
    let fixture = Fixture::new("pushed");
    let url = &fixture.url;
    fixture.worktree("x");
    write(
        &fixture.plans,
        &format!(
            "feature/x {url} KEY-1 12:00\nfeature/x {OTHER_URL} KEY-9 12:00\nfeature/y {url} KEY-2 12:01\n"
        ),
    );
    // From a subdirectory: the command finds the main checkout itself.
    let sub = fixture.clone.join("sub");
    std::fs::create_dir(&sub).expect("create the subdirectory");
    let out = run(fixture.command(&["x"]).current_dir(&sub), "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!fixture.has_branch("feature/x"), "{}", out.text());
    assert_eq!(
        fixture.plan_lines(),
        [
            format!("feature/x {OTHER_URL} KEY-9 12:00"),
            format!("feature/y {url} KEY-2 12:01"),
        ]
    );
}

#[test]
fn deleting_a_branch_a_merged_pr_shipped_drops_its_plan_line() {
    let fixture = Fixture::new("merged");
    let url = &fixture.url;
    fixture.worktree("z");
    fixture.merged_pr_ships_every_branch();
    write(
        &fixture.plans,
        &format!("feature/z {url} KEY-3 12:02\nfeature/y {url} KEY-2 12:01\n"),
    );
    let out = fixture.remove(&["z"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        fixture.plan_lines(),
        [format!("feature/y {url} KEY-2 12:01")]
    );
}

#[test]
fn plan_line_is_matched_on_the_push_url_of_origin() {
    let fixture = Fixture::new("push-url");
    let url = &fixture.url;
    fixture.worktree("v");
    fixture.merged_pr_ships_every_branch();
    let push_url = fixture.tmp.path().join("push.git").display().to_string();
    git(fixture.tmp.path(), &["init", "-q", "--bare", "push.git"]);
    git(
        &fixture.clone,
        &["remote", "set-url", "--push", "origin", &push_url],
    );
    write(
        &fixture.plans,
        &format!("feature/v {push_url} KEY-5 12:03\nfeature/v {url} KEY-6 12:04\n"),
    );
    let out = fixture.remove(&["v"]);
    assert_eq!(
        fixture.plan_lines(),
        [format!("feature/v {url} KEY-6 12:04")],
        "{}",
        out.text()
    );
}

#[test]
fn unreadable_push_url_keeps_the_plan_line_and_says_so() {
    let fixture = Fixture::new("no-push-url");
    let url = &fixture.url;
    fixture.worktree("u");
    fixture.merged_pr_ships_every_branch();
    let wrapper_dir = fixture.tmp.path().join("nourl");
    executable(
        &wrapper_dir.join("git"),
        &format!(
            "#!/bin/sh\n[ \"$1 $2 $3\" = \"remote get-url --push\" ] && exit 2\nexec \"{}\" \"$@\"\n",
            find_git().display()
        ),
    );
    write(&fixture.plans, &format!("feature/u {url} KEY-7 12:05\n"));
    let bin = fixture.tmp.path().join("bin");
    let out = run(
        fixture
            .command(&["u"])
            .env("PATH", path_with(&[&wrapper_dir, &bin])),
        "",
    );
    assert!(!fixture.has_branch("feature/u"), "{}", out.text());
    assert_eq!(
        fixture.plan_lines(),
        [format!("feature/u {url} KEY-7 12:05")]
    );
    assert!(
        out.text().contains("origin has no push URL"),
        "{}",
        out.text()
    );
}

#[test]
fn unset_plans_file_still_deletes_the_branch_and_says_the_line_stayed() {
    let fixture = Fixture::new("no-plans");
    fixture.worktree("w");
    fixture.merged_pr_ships_every_branch();
    let out = run(
        fixture.command(&["w"]).env_remove("AGENT_APPROVED_PLANS"),
        "",
    );
    assert!(!fixture.has_branch("feature/w"), "{}", out.text());
    assert!(
        out.text()
            .contains("Kept feature/w's line in approved-plans"),
        "{}",
        out.text()
    );
}

/// Run `--merged` over three directories git lists as no worktree, as a merged worker's
/// open session leaves them: one empty, one holding a file, one holding an empty file.
fn sweep_leftovers(test: &str) -> (Fixture, Output) {
    let fixture = Fixture::new(test);
    fixture.merged_pr_ships_every_branch();
    let worktrees = fixture.clone.join(".worktrees");
    std::fs::create_dir_all(worktrees.join("gone/.claude/.cc-writes"))
        .expect("create the empty leftover");
    write(&worktrees.join("held/.claude/f"), "x\n");
    write(&worktrees.join("heldempty/.claude/f"), "");
    let out = fixture.remove(&["--merged"]);
    assert_eq!(out.code, 0, "{}", out.text());
    (fixture, out)
}

fn leftover(fixture: &Fixture, rel: &str) -> PathBuf {
    Path::new(&fixture.clone).join(".worktrees").join(rel)
}

#[test]
fn merged_sweep_removes_an_empty_leftover_directory() {
    let (fixture, out) = sweep_leftovers("leftover-empty");
    assert!(!leftover(&fixture, "gone").exists(), "{}", out.text());
    assert!(
        !out.text().contains("Kept .worktrees/gone"),
        "{}",
        out.text()
    );
}

#[test]
fn merged_sweep_keeps_a_leftover_directory_holding_a_file() {
    let (fixture, out) = sweep_leftovers("leftover-file");
    assert!(
        leftover(&fixture, "held/.claude/f").is_file(),
        "{}",
        out.text()
    );
    assert!(
        out.text()
            .contains("Kept .worktrees/held: not a registered worktree"),
        "{}",
        out.text()
    );
}

#[test]
fn merged_sweep_keeps_a_leftover_directory_holding_an_empty_file() {
    let (fixture, out) = sweep_leftovers("leftover-empty-file");
    assert!(
        leftover(&fixture, "heldempty/.claude/f").exists(),
        "{}",
        out.text()
    );
    assert!(
        out.text()
            .contains("Kept .worktrees/heldempty: not a registered worktree"),
        "{}",
        out.text()
    );
}

#[test]
fn a_planted_graft_does_not_pass_an_unpushed_commit_for_a_pushed_one() {
    let fixture = Fixture::new("graft");
    fixture.worktree("g");
    let dir = fixture.clone.join(".worktrees/g");
    let tree = git_stdout(&dir, &["rev-parse", "HEAD^{tree}"]);
    // A root commit, so the graft below makes no loop.
    let orphan = git_stdout(
        &dir,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit-tree",
            &tree,
            "-m",
            "unpushed",
        ],
    );
    git(&dir, &["reset", "-q", "--hard", &orphan]);
    // Origin's tip read as a child of the unpushed commit.
    let pushed = git_stdout(&fixture.clone, &["rev-parse", "origin/feature/g"]);
    write(
        &fixture.clone.join(".git/info/grafts"),
        &format!("{pushed} {orphan}\n"),
    );
    git(
        &fixture.clone,
        &["merge-base", "--is-ancestor", &orphan, &pushed],
    );
    let out = fixture.remove(&["g"]);
    assert!(fixture.has_branch("feature/g"), "{}", out.text());
}

#[test]
fn a_planted_commondir_stops_the_removal() {
    let fixture = Fixture::new("commondir");
    fixture.worktree("g");
    plant_commondir(&fixture.clone);
    let out = fixture.remove(&["g"]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(out.stderr.contains("commondir"), "{}", out.stderr);
    assert!(leftover(&fixture, "g").is_dir(), "{}", out.text());
}

#[test]
fn a_forged_tracking_ref_does_not_pass_an_unpushed_commit_for_a_pushed_one() {
    let fixture = Fixture::new("tracking-ref");
    fixture.worktree("g");
    let dir = fixture.clone.join(".worktrees/g");
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "unpushed"]);
    let tip = git_stdout(&dir, &["rev-parse", "HEAD"]);
    // The command fetches first, which resets the ref, so the forge lands after each fetch.
    let wrapper_dir = fixture.tmp.path().join("forge");
    executable(
        &wrapper_dir.join("git"),
        &format!(
            "#!/bin/sh\n'{git}' \"$@\"\ncode=$?\ncase \" $* \" in *' fetch '*) '{git}' -C '{clone}' update-ref refs/remotes/origin/feature/g {tip} ;; esac\nexit $code\n",
            git = find_git().display(),
            clone = fixture.clone.display(),
        ),
    );
    let bin = fixture.tmp.path().join("bin");
    let out = run(
        fixture
            .command(&["g"])
            .env("PATH", path_with(&[&wrapper_dir, &bin])),
        "",
    );
    let tracked = git_stdout(&fixture.clone, &["rev-parse", "origin/feature/g"]);
    assert_eq!(tracked, tip, "{}", out.text());
    assert!(fixture.has_branch("feature/g"), "{}", out.text());
}

#[test]
fn a_commondir_planted_mid_run_does_not_redirect_the_remote_read() {
    let fixture = Fixture::new("late-commondir");
    fixture.worktree("g");
    let dir = fixture.clone.join(".worktrees/g");
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "unpushed"]);
    let tip = git_stdout(&dir, &["rev-parse", "HEAD"]);
    // A second origin that does hold the unpushed commit.
    let other = fixture.tmp.path().join("other.git").display().to_string();
    git(fixture.tmp.path(), &["init", "-q", "--bare", "other.git"]);
    git(&fixture.clone, &["push", "-q", &other, "feature/g"]);
    // The copy whose config names it, set aside until the worktree is gone: planted any
    // earlier, the check at the start would stop the run.
    plant_commondir(&fixture.clone);
    let (commondir, staged) = (
        fixture.clone.join(".git/commondir"),
        fixture.tmp.path().join("staged-commondir"),
    );
    std::fs::rename(&commondir, &staged).expect("set the commondir file aside");
    let copy = fixture.tmp.path().join("planted.git");
    std::fs::remove_dir_all(copy.join("worktrees")).expect("drop the copy's worktrees");
    let config = copy.join("config").display().to_string();
    git(
        &fixture.clone,
        &["config", "-f", &config, "remote.origin.url", &other],
    );
    let wrapper_dir = fixture.tmp.path().join("plant");
    executable(
        &wrapper_dir.join("git"),
        &format!(
            "#!/bin/sh\n'{git}' \"$@\"\ncode=$?\ncase \" $* \" in *' worktree remove '*) mv '{staged}' '{commondir}' ;; esac\nexit $code\n",
            git = find_git().display(),
            staged = staged.display(),
            commondir = commondir.display(),
        ),
    );
    let bin = fixture.tmp.path().join("bin");
    let out = run(
        fixture
            .command(&["g"])
            .env("PATH", path_with(&[&wrapper_dir, &bin])),
        "",
    );
    let listed = git_stdout(&fixture.clone, &["ls-remote", "origin", "feature/g"]);
    assert!(listed.starts_with(&tip), "{}", out.text());
    assert!(fixture.has_branch("feature/g"), "{}", out.text());
}

#[test]
fn worktree_named_in_the_wrong_case_is_removed_not_taken_for_a_leftover() {
    let fixture = Fixture::new("wrong-case");
    fixture.worktree("c");
    // Only a case-insensitive filesystem resolves the wrong case to the worktree.
    if !leftover(&fixture, "C").is_dir() {
        return;
    }
    fixture.merged_pr_ships_every_branch();
    let out = fixture.remove(&["C"]);
    assert!(!leftover(&fixture, "c").exists(), "{}", out.text());
    assert!(
        !out.text().contains("not a registered worktree"),
        "{}",
        out.text()
    );
}
