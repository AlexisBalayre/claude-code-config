mod common;

use common::{git, hook, run, write, Output, TempDir};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};

const SKILL: &str = ".claude/skills/lead/SKILL.md";

/// A checkout `main` with the worktree `.worktrees/issue-1`, a staged copy of two drafts, and a
/// directory `outside` the worktree that no install may touch.
struct Fixture {
    _tmp: TempDir,
    main: PathBuf,
    tree: PathBuf,
    work: PathBuf,
    copy: PathBuf,
    outside: PathBuf,
}

impl Fixture {
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let main = root.join("main");
        git(&root, &["init", "-q", "-b", "main", "main"]);
        let tree = main.join(".worktrees/issue-1");
        let work = root.join("work");
        let copy = work.join("staged");
        let outside = root.join("outside");
        write(&copy.join(".claude/hooks/README.md"), "new readme\n");
        write(&copy.join(SKILL), "new skill\n");
        write(&tree.join(".claude/hooks/README.md"), "old readme\n");
        for dir in [&outside, &work.join("handoffs")] {
            fs::create_dir_all(dir).expect("create a fixture directory");
        }
        Fixture {
            _tmp: tmp,
            main,
            tree,
            work,
            copy,
            outside,
        }
    }

    fn command(&self, copy: &Path) -> std::process::Command {
        let mut command = hook("install-drafts");
        command
            .arg("w-1")
            .arg(copy)
            .current_dir(&self.main)
            .env("AGENT_WORK", &self.work);
        command
    }

    fn install(&self) -> Output {
        run(&mut self.command(&self.copy), "")
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.tree.join(file)).expect("read the installed file")
    }

    /// Assert `out` refuses for `reason`, with the first draft in line not installed either.
    fn assert_refused(&self, out: Output, reason: &str) {
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(
            out.stderr.contains(reason),
            "want {reason:?}: {}",
            out.stderr
        );
        assert_eq!(self.read(".claude/hooks/README.md"), "old readme\n");
        assert_eq!(
            fs::read_dir(&self.outside).expect("list outside").count(),
            usize::from(self.outside.join("kept").exists()),
            "a file arrived outside the worktree"
        );
    }
}

fn mode(path: &Path) -> u32 {
    let found = fs::metadata(path).expect("stat the file");
    found.permissions().mode() & 0o777
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

#[test]
fn installs_the_copy_creating_directories_and_keeping_modes_as_cp_does() {
    let fixture = Fixture::new("drafts-clean");
    chmod(&fixture.tree.join(".claude/hooks/README.md"), 0o755);
    chmod(&fixture.copy.join(SKILL), 0o700);
    let out = fixture.install();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read(".claude/hooks/README.md"), "new readme\n");
    assert_eq!(fixture.read(SKILL), "new skill\n");
    assert_eq!(mode(&fixture.tree.join(".claude/hooks/README.md")), 0o755);
    assert_eq!(mode(&fixture.tree.join(SKILL)), 0o700);
    assert!(out.stdout.contains(SKILL), "{}", out.stdout);
}

#[test]
fn adds_the_copy_s_execute_bits_to_an_existing_target_and_clears_none() {
    let fixture = Fixture::new("drafts-exec-bits");
    chmod(&fixture.tree.join(".claude/hooks/README.md"), 0o644);
    chmod(&fixture.copy.join(".claude/hooks/README.md"), 0o755);
    write(&fixture.tree.join(SKILL), "old skill\n");
    chmod(&fixture.tree.join(SKILL), 0o755);
    chmod(&fixture.copy.join(SKILL), 0o644);
    let out = fixture.install();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(mode(&fixture.tree.join(".claude/hooks/README.md")), 0o755);
    assert_eq!(mode(&fixture.tree.join(SKILL)), 0o755);
    assert_eq!(fixture.read(SKILL), "new skill\n");
}

#[test]
fn replaces_a_longer_existing_target_without_leaving_its_tail() {
    let fixture = Fixture::new("drafts-shorter-draft");
    let target = fixture.tree.join(".claude/hooks/README.md");
    write(&target, "old readme that is much longer\n");
    write(&fixture.copy.join(".claude/hooks/README.md"), "new\n");
    let out = fixture.install();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read(".claude/hooks/README.md"), "new\n");
}

#[test]
fn leaves_no_staged_file_after_an_install() {
    let clean = Fixture::new("drafts-no-stage-left");
    let out = clean.install();
    assert_eq!(out.code, 0, "{}", out.text());
    for dir in [".claude", ".claude/hooks", ".claude/skills/lead"] {
        let names: Vec<_> = fs::read_dir(clean.tree.join(dir))
            .expect("list")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert!(
            names.iter().all(|name| !name.contains(".install-")),
            "{names:?}"
        );
    }
}

#[test]
fn replaces_a_target_atomically_so_its_old_inode_is_left_alone() {
    // The rename swaps the name: a reader holding the old file open still sees its old bytes.
    let fixture = Fixture::new("drafts-atomic");
    let target = fixture.tree.join(".claude/hooks/README.md");
    let held = fs::File::open(&target).expect("open the old target");
    let out = fixture.install();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.read(".claude/hooks/README.md"), "new readme\n");
    assert_eq!(std::io::read_to_string(held).expect("read"), "old readme\n");
}

#[test]
fn refuses_a_linked_directory_on_a_target_s_path() {
    for (test, linked) in [
        ("drafts-link-top", ".claude/skills"),
        ("drafts-link-deep", ".claude/skills/lead"),
    ] {
        let fixture = Fixture::new(test);
        let link = fixture.tree.join(linked);
        fs::create_dir_all(link.parent().expect("a parent")).expect("create parents");
        symlink(&fixture.outside, &link).expect("plant the link");
        fixture.assert_refused(fixture.install(), "is a link");
    }
}

#[test]
fn refuses_a_linked_directory_that_stays_inside_the_worktree() {
    let fixture = Fixture::new("drafts-link-inside");
    fs::create_dir_all(fixture.tree.join("elsewhere")).expect("create the directory");
    symlink("../elsewhere", fixture.tree.join(".claude/skills")).expect("plant the link");
    fixture.assert_refused(fixture.install(), "is a link");
}

#[test]
fn writes_nothing_through_a_linked_folder_to_a_file_already_outside() {
    for (test, linked) in [
        ("drafts-outside-mid", ".claude/skills"),
        ("drafts-outside-deep", ".claude/skills/lead"),
    ] {
        let fixture = Fixture::new(test);
        let mut at = fixture.outside.clone();
        // The target already stands where a followed link would land.
        at.extend(Path::new(SKILL).strip_prefix(linked));
        write(&at, "kept\n");
        let link = fixture.tree.join(linked);
        fs::create_dir_all(link.parent().expect("a parent")).expect("create parents");
        symlink(&fixture.outside, &link).expect("plant the link");
        let out = fixture.install();
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(out.stderr.contains("is a link"), "{}", out.stderr);
        assert_eq!(fs::read_to_string(&at).expect("read"), "kept\n");
        assert_eq!(fixture.read(".claude/hooks/README.md"), "old readme\n");
    }
}

#[test]
fn refuses_a_target_that_is_a_link() {
    let dangling = Fixture::new("drafts-link-dangling");
    fs::create_dir_all(dangling.tree.join(".claude/skills/lead")).expect("create parents");
    symlink(dangling.outside.join("new"), dangling.tree.join(SKILL)).expect("plant the link");
    dangling.assert_refused(dangling.install(), "is a link");

    let hard = Fixture::new("drafts-link-hard");
    let kept = hard.outside.join("kept");
    write(&kept, "kept\n");
    fs::create_dir_all(hard.tree.join(".claude/skills/lead")).expect("create parents");
    fs::hard_link(&kept, hard.tree.join(SKILL)).expect("plant the hard link");
    hard.assert_refused(hard.install(), "is a link");
    assert_eq!(fs::read_to_string(&kept).expect("read"), "kept\n");
}

#[test]
fn refuses_what_would_stop_the_install_halfway() {
    let file = Fixture::new("drafts-file-for-dir");
    write(&file.tree.join(".claude/skills"), "a file\n");
    file.assert_refused(file.install(), "is in the way");

    let dir = Fixture::new("drafts-dir-for-file");
    fs::create_dir_all(dir.tree.join(SKILL)).expect("create the directory");
    dir.assert_refused(dir.install(), "is in the way");
}

#[test]
fn refuses_a_link_in_the_copy() {
    let fixture = Fixture::new("drafts-link-in-copy");
    let secret = fixture.work.join("secret");
    write(&secret, "secret\n");
    symlink(&secret, fixture.copy.join("zz")).expect("plant the link");
    fixture.assert_refused(fixture.install(), "in the copy is a link");
}

#[test]
fn refuses_a_hard_link_or_a_link_deep_in_the_copy() {
    let hard = Fixture::new("drafts-hard-link-in-copy");
    let secret = hard.work.join("secret");
    write(&secret, "secret\n");
    fs::hard_link(&secret, hard.copy.join(".claude/zz")).expect("plant the hard link");
    hard.assert_refused(hard.install(), "in the copy is a link");

    let deep = Fixture::new("drafts-link-deep-in-copy");
    symlink(&deep.work, deep.copy.join(".claude/hooks/zz")).expect("plant the link");
    deep.assert_refused(deep.install(), "in the copy is a link");
}

#[test]
fn refuses_a_copy_that_resolves_under_handoffs() {
    let fixture = Fixture::new("drafts-handoffs");
    let handoffs = fixture.work.join("handoffs");
    let drafts = handoffs.join("w-1-protected");
    write(&drafts.join(SKILL), "unread\n");
    let link = fixture.work.join("looks-staged");
    symlink(&handoffs, &link).expect("plant the link");
    for copy in [&handoffs, &drafts, &link.join("w-1-protected")] {
        let out = run(&mut fixture.command(copy), "");
        fixture.assert_refused(out, "is under handoffs/");
    }
}

#[test]
fn refuses_a_copy_that_is_a_link() {
    let fixture = Fixture::new("drafts-copy-link");
    let link = fixture.work.join("linked-copy");
    symlink(&fixture.copy, &link).expect("plant the link");
    for copy in [link.clone(), link.join(""), link.join(".")] {
        let out = run(&mut fixture.command(&copy), "");
        fixture.assert_refused(out, "is a link; install the copy you read");
    }
}

#[test]
fn refuses_a_copy_that_resolves_under_the_worktree() {
    let fixture = Fixture::new("drafts-copy-in-tree");
    let drafts = fixture.tree.join("drafts");
    write(&drafts.join(SKILL), "unread\n");
    let link = fixture.work.join("looks-staged");
    symlink(&fixture.tree, &link).expect("plant the link");
    for copy in [&fixture.tree, &drafts, &link.join("drafts")] {
        let out = run(&mut fixture.command(copy), "");
        fixture.assert_refused(out, "is under the worktree");
    }
}

#[test]
fn refuses_a_worker_session() {
    let fixture = Fixture::new("drafts-worker");
    let mut command = fixture.command(&fixture.copy);
    command.env("AGENT_WORKER", "w-1");
    let out = run(&mut command, "");
    fixture.assert_refused(out, "not in a worker session");
}

#[test]
fn refuses_to_run_inside_a_worktree() {
    let fixture = Fixture::new("drafts-in-tree");
    let mut command = fixture.command(&fixture.copy);
    command.current_dir(&fixture.tree);
    let out = run(&mut command, "");
    fixture.assert_refused(out, "from the main checkout");
}

#[test]
fn refuses_a_copy_not_below_the_state_directory() {
    let fixture = Fixture::new("drafts-copy-elsewhere");
    let elsewhere = fixture.work.with_file_name("elsewhere");
    let drafts = elsewhere.join("drafts");
    write(&drafts.join(SKILL), "unread\n");
    let link = fixture.work.join("looks-staged");
    symlink(&elsewhere, &link).expect("plant the link");
    for copy in [&drafts, &link.join("drafts"), &fixture.work] {
        let out = run(&mut fixture.command(copy), "");
        fixture.assert_refused(out, "is not below the state directory");
    }
}

#[test]
fn refuses_an_extra_argument() {
    let fixture = Fixture::new("drafts-extra-arg");
    let mut command = fixture.command(&fixture.copy);
    command.arg("extra");
    let out = run(&mut command, "");
    fixture.assert_refused(out, "usage: claude-hooks install-drafts");
}

#[test]
fn refuses_a_special_file_in_the_copy() {
    let fixture = Fixture::new("drafts-fifo-in-copy");
    let made = std::process::Command::new("mkfifo")
        .arg(fixture.copy.join("zz"))
        .status()
        .expect("run mkfifo");
    assert!(made.success());
    fixture.assert_refused(fixture.install(), "a link or a special file");
}

#[test]
fn refuses_a_target_it_cannot_examine_before_writing_any() {
    // Root ignores permission bits.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let fixture = Fixture::new("drafts-unsearchable");
    let dir = fixture.tree.join(".claude/skills");
    fs::create_dir_all(&dir).expect("create the directory");
    chmod(&dir, 0o000);
    let out = fixture.install();
    chmod(&dir, 0o755);
    fixture.assert_refused(out, "Permission denied");
}

#[test]
fn refuses_handoffs_when_the_state_directory_is_reached_through_a_link() {
    let fixture = Fixture::new("drafts-work-link");
    let alias = fixture.work.with_file_name("work-link");
    symlink(&fixture.work, &alias).expect("link the state directory");
    let drafts = fixture.work.join("handoffs/w-1-protected");
    write(&drafts.join(SKILL), "unread\n");
    let mut command = fixture.command(&drafts);
    command.env("AGENT_WORK", &alias);
    let out = run(&mut command, "");
    fixture.assert_refused(out, "is under handoffs/");
}

#[test]
fn refuses_handoffs_of_the_default_state_directory() {
    let fixture = Fixture::new("drafts-default-work");
    let home = fixture.main.parent().expect("a parent directory");
    let drafts = home.join(".agent-work/main/handoffs/w-1-protected");
    write(&drafts.join(SKILL), "unread\n");
    let mut command = fixture.command(&drafts);
    command.env_remove("AGENT_WORK").env("HOME", home);
    let out = run(&mut command, "");
    fixture.assert_refused(out, "is under handoffs/");
}

#[test]
fn refuses_a_main_checkout_whose_git_names_another_repository() {
    let fixture = Fixture::new("drafts-commondir");
    write(&fixture.main.join(".git/commondir"), "../elsewhere\n");
    fixture.assert_refused(fixture.install(), "commondir");
}

#[test]
fn refuses_a_name_that_is_not_a_handle_and_an_issue() {
    let fixture = Fixture::new("drafts-name");
    for name in ["w1", "W-1", "w-01", "w-1x"] {
        let mut command = hook("install-drafts");
        command
            .arg(name)
            .arg(&fixture.copy)
            .current_dir(&fixture.main)
            .env("AGENT_WORK", &fixture.work);
        let out = run(&mut command, "");
        fixture.assert_refused(out, "the worker name must be");
    }
}

#[test]
fn refuses_a_copy_with_no_file_and_a_path_still_spelled_dot_claude() {
    let empty = Fixture::new("drafts-empty-copy");
    fs::remove_dir_all(&empty.copy).expect("empty the copy");
    fs::create_dir_all(&empty.copy).expect("recreate the copy");
    empty.assert_refused(empty.install(), "holds no file to install");

    let spelled = Fixture::new("drafts-dot-claude");
    write(&spelled.copy.join("dot-claude/hooks/new.md"), "draft\n");
    spelled.assert_refused(spelled.install(), "dot-claude");
}

#[test]
fn refuses_an_unreadable_draft_or_an_unwritable_target_before_writing_any() {
    // Root ignores permission bits.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let unreadable = Fixture::new("drafts-unreadable");
    let draft = unreadable.copy.join(SKILL);
    chmod(&draft, 0o000);
    let out = unreadable.install();
    chmod(&draft, 0o644);
    unreadable.assert_refused(out, "Permission denied");

    let unwritable = Fixture::new("drafts-unwritable");
    let target = unwritable.tree.join(SKILL);
    write(&target, "old skill\n");
    chmod(&target, 0o444);
    let out = unwritable.install();
    chmod(&target, 0o644);
    unwritable.assert_refused(out, "Permission denied");
}

#[test]
fn refuses_a_worker_with_no_worktree_or_several() {
    let none = Fixture::new("drafts-no-worktree");
    fs::remove_dir_all(&none.tree).expect("remove the worktree");
    let out = none.install();
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(
        out.stderr.contains("no worktree for issue-1"),
        "{}",
        out.stderr
    );

    let several = Fixture::new("drafts-two-worktrees");
    fs::create_dir_all(several.main.join(".worktrees/issue-1-again")).expect("add a worktree");
    several.assert_refused(several.install(), "several worktrees for issue-1");
}
