mod common;

use common::{git, hook, run, write, Output, TempDir};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

/// A checkout `main` with the worktree `.worktrees/issue-1`, and a directory `outside` it holding
/// a file `f` that no delete may touch.
struct Fixture {
    _tmp: TempDir,
    main: PathBuf,
    tree: PathBuf,
    outside: PathBuf,
}

impl Fixture {
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let main = root.join("main");
        git(&root, &["init", "-q", "-b", "main", "main"]);
        let tree = main.join(".worktrees/issue-1");
        let outside = root.join("outside");
        write(&tree.join("keep.txt"), "kept\n");
        write(&outside.join("f"), "outside\n");
        Fixture {
            _tmp: tmp,
            main,
            tree,
            outside,
        }
    }

    fn remove(&self, paths: &[&str]) -> Output {
        let mut command = hook("remove-path");
        command.arg("w-1").args(paths).current_dir(&self.main);
        run(&mut command, "")
    }

    fn refused(&self, paths: &[&str], reason: &str) {
        let out = self.remove(paths);
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(
            out.stderr.contains(reason),
            "want {reason:?}: {}",
            out.stderr
        );
        assert!(self.tree.join("keep.txt").exists());
        assert_eq!(
            fs::read_to_string(self.outside.join("f")).ok().as_deref(),
            Some("outside\n"),
            "a file outside the worktree changed"
        );
    }
}

#[test]
fn removes_files_below_dot_claude_and_elsewhere_and_reports_the_gone() {
    let f = Fixture::new("rm-clean");
    write(&f.tree.join(".claude/skills/x/SKILL.md"), "x\n");
    write(&f.tree.join("a/.env.local"), "secret\n");
    let out = f.remove(&[
        ".claude/skills/x/SKILL.md",
        "a/.env.local",
        "nope/f",
        "a/none",
    ]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        out.stdout,
        "removed .claude/skills/x/SKILL.md\nremoved a/.env.local\ngone nope/f\ngone a/none\n"
    );
    assert!(!f.tree.join("a/.env.local").exists());
    assert!(f.tree.join("keep.txt").exists());
    assert_eq!(f.remove(&["a/.env.local"]).stdout, "gone a/.env.local\n");
}

#[test]
fn refuses_a_link_at_a_folder_at_any_depth_and_removes_nothing_through_it() {
    for (depth, path) in [("1", "d/f"), ("2", "a/d/f"), ("3", "a/b/d/f")] {
        let f = Fixture::new(&format!("rm-link-folder-{depth}"));
        let parent = f.tree.join(path).parent().expect("parent").to_path_buf();
        fs::create_dir_all(parent.parent().expect("grandparent")).expect("make the folders");
        symlink(&f.outside, &parent).expect("plant the link");
        f.refused(&[path], "is a link");
        assert!(f.outside.join("f").exists());
    }
}

#[test]
fn refuses_a_dangling_link_at_a_folder() {
    let f = Fixture::new("rm-dangling");
    symlink(f.outside.join("absent"), f.tree.join("d")).expect("plant the link");
    f.refused(&["d/f"], "is a link");
}

#[test]
fn removes_a_link_at_the_last_name_and_leaves_its_destination() {
    let f = Fixture::new("rm-last-link");
    symlink(f.outside.join("f"), f.tree.join("l")).expect("plant the link");
    let out = f.remove(&["l"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(f.tree.join("l").symlink_metadata().is_err());
    assert!(f.outside.join("f").exists());
}

#[test]
fn refuses_a_folder_and_a_file_where_a_folder_is_wanted() {
    let f = Fixture::new("rm-kinds");
    fs::create_dir_all(f.tree.join("dir")).expect("make a folder");
    f.refused(&["dir"], "files and links only");
    f.refused(&["keep.txt/x"], "is in the way");
}

#[test]
fn refuses_a_bad_shape_and_removes_none_of_the_valid_paths_before_it() {
    let f = Fixture::new("rm-shape");
    for bad in [
        "",
        "/etc/x",
        "a/../keep.txt",
        "./keep.txt",
        "a b",
        "a;b",
        "a//b",
        "keep.txt/",
        "a//b/..",
    ] {
        f.refused(&["keep.txt", bad], "is not a path below the worktree root");
    }
}

#[test]
fn refuses_a_worker_session_the_worktree_and_a_bad_name() {
    let f = Fixture::new("rm-front");
    let mut command = hook("remove-path");
    command
        .args(["w-1", "keep.txt"])
        .current_dir(&f.main)
        .env("AGENT_WORKER", "w-1");
    let out = run(&mut command, "");
    assert!(
        out.stderr.contains("not in a worker session"),
        "{}",
        out.stderr
    );

    let mut command = hook("remove-path");
    command.args(["w-1", "keep.txt"]).current_dir(&f.tree);
    let out = run(&mut command, "");
    assert!(
        out.stderr.contains("from the main checkout"),
        "{}",
        out.stderr
    );

    let mut command = hook("remove-path");
    command.args(["Bad", "keep.txt"]).current_dir(&f.main);
    let out = run(&mut command, "");
    assert!(out.stderr.contains("<handle>-<N>"), "{}", out.stderr);
    assert!(f.tree.join("keep.txt").exists());
}
