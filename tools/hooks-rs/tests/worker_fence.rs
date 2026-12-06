mod common;

use common::{hook, run, write, TempDir};
use serde_json::{json, Value};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

struct Fence {
    _tmp: TempDir,
    /// The main checkout, which holds the worker's worktree and a sibling's.
    main: PathBuf,
    tree: PathBuf,
    work: PathBuf,
}

impl Fence {
    fn new(test: &str) -> Fence {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("a physical temp path");
        let main = root.join("repo");
        let tree = main.join(".worktrees/issue-1");
        let work = root.join("work");
        write(&main.join("README.md"), "main\n");
        write(&tree.join("f"), "a\n");
        std::fs::create_dir_all(work.join("handoffs")).expect("create handoffs");
        std::fs::create_dir_all(main.join(".worktrees/issue-2")).expect("create a sibling");
        Fence {
            _tmp: tmp,
            main,
            tree,
            work,
        }
    }

    fn call(&self, tool: &str, input: Value) -> String {
        let payload = json!({"cwd": &self.tree, "tool_name": tool, "tool_input": input});
        let mut fence = hook("worker-fence");
        fence
            .env("AGENT_WORKTREE", &self.tree)
            .env("AGENT_WORK", &self.work);
        let out = run(&mut fence, &payload.to_string());
        assert_eq!(out.code, 0, "{}", out.text());
        if out.stdout.is_empty() {
            return "none".to_owned();
        }
        let output: Value = serde_json::from_str(&out.stdout).expect("the decision is JSON");
        output["hookSpecificOutput"]["permissionDecision"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn write_to(&self, path: &Path) -> String {
        self.call("Write", json!({"file_path": path, "content": "x"}))
    }
}

#[test]
fn a_write_to_the_main_checkout_is_denied() {
    let fence = Fence::new("wf-main");
    assert_eq!(fence.write_to(&fence.main.join("README.md")), "deny");
}

#[test]
fn a_new_file_at_the_main_checkouts_root_is_denied() {
    let fence = Fence::new("wf-main-new");
    assert_eq!(fence.write_to(&fence.main.join("new.md")), "deny");
}

#[test]
fn a_write_in_a_sibling_worktree_is_denied() {
    let fence = Fence::new("wf-sibling");
    let sibling = fence.main.join(".worktrees/issue-2/f");
    assert_eq!(fence.write_to(&sibling), "deny");
}

#[test]
fn a_worktree_whose_name_extends_the_workers_is_denied() {
    let fence = Fence::new("wf-prefix");
    let longer = fence.main.join(".worktrees/issue-10/f");
    assert_eq!(fence.write_to(&longer), "deny");
}

#[test]
fn a_write_in_the_workers_worktree_gets_no_decision() {
    let fence = Fence::new("wf-own");
    assert_eq!(fence.write_to(&fence.tree.join("f")), "none");
}

#[test]
fn a_new_file_in_a_new_directory_of_the_worktree_gets_no_decision() {
    let fence = Fence::new("wf-own-new");
    assert_eq!(fence.write_to(&fence.tree.join("a/b/c.md")), "none");
}

#[test]
fn a_relative_path_resolves_against_the_sessions_directory() {
    let fence = Fence::new("wf-relative");
    assert_eq!(fence.write_to(Path::new("f")), "none");
}

#[test]
fn a_handoff_gets_no_decision() {
    let fence = Fence::new("wf-handoff");
    let handoff = fence.work.join("handoffs/2026-01-31-w5-1.md");
    assert_eq!(fence.write_to(&handoff), "none");
}

#[test]
fn the_rest_of_the_state_directory_is_denied() {
    let fence = Fence::new("wf-state");
    assert_eq!(fence.write_to(&fence.work.join("grants/x")), "deny");
}

#[test]
fn a_link_in_the_worktree_to_the_main_checkout_is_denied() {
    let fence = Fence::new("wf-link-dir");
    symlink(&fence.main, fence.tree.join("out")).expect("link");
    assert_eq!(fence.write_to(&fence.tree.join("out/README.md")), "deny");
}

#[test]
fn a_linked_file_in_the_worktree_is_judged_by_its_target() {
    let fence = Fence::new("wf-link-file");
    symlink(fence.main.join("README.md"), fence.tree.join("README.md")).expect("link");
    assert_eq!(fence.write_to(&fence.tree.join("README.md")), "deny");
}

#[test]
fn a_dangling_link_in_the_worktree_is_denied() {
    let fence = Fence::new("wf-link-dangling");
    symlink(fence.main.join("new.md"), fence.tree.join("new.md")).expect("link");
    assert_eq!(fence.write_to(&fence.tree.join("new.md")), "deny");
}

#[test]
fn a_link_in_the_handoffs_directory_out_of_it_is_denied() {
    let fence = Fence::new("wf-link-handoffs");
    symlink(&fence.main, fence.work.join("handoffs/out")).expect("link");
    let target = fence.work.join("handoffs/out/README.md");
    assert_eq!(fence.write_to(&target), "deny");
}

fn write_through_linked_roots(fence: &Fence, tree: &Path, work: &Path, target: &Path) -> String {
    let payload =
        json!({"cwd": &fence.tree, "tool_name": "Write", "tool_input": {"file_path": target}});
    let mut cmd = hook("worker-fence");
    cmd.env("AGENT_WORKTREE", tree).env("AGENT_WORK", work);
    run(&mut cmd, &payload.to_string()).stdout
}

#[test]
fn a_worktree_named_through_a_link_still_gets_no_decision() {
    let fence = Fence::new("wf-root-link");
    let alias = fence.main.join("alias");
    symlink(&fence.tree, &alias).expect("link");
    let out = write_through_linked_roots(&fence, &alias, &fence.work, &fence.tree.join("f"));
    assert_eq!(out, "");
}

#[test]
fn a_state_directory_named_through_a_link_still_gets_no_decision() {
    let fence = Fence::new("wf-work-link");
    let alias = fence.main.join("work-alias");
    symlink(&fence.work, &alias).expect("link");
    let target = fence.work.join("handoffs/x.md");
    assert_eq!(
        write_through_linked_roots(&fence, &fence.tree, &alias, &target),
        ""
    );
}

#[test]
fn a_dot_dot_segment_is_denied_even_when_it_lands_inside() {
    let fence = Fence::new("wf-dotdot");
    std::fs::create_dir(fence.tree.join("a")).expect("create a directory to step out of");
    let path = fence.tree.join("a/../f");
    assert_eq!(fence.write_to(&path), "deny");
}

#[test]
fn a_home_relative_path_is_denied() {
    let fence = Fence::new("wf-tilde");
    assert_eq!(fence.write_to(Path::new("~/f")), "deny");
}

#[test]
fn each_file_tool_is_fenced_by_its_own_path_key() {
    let fence = Fence::new("wf-tools");
    let readme = fence.main.join("README.md");
    assert_eq!(
        [
            fence.call("Edit", json!({"file_path": &readme})),
            fence.call("MultiEdit", json!({"file_path": &readme})),
            fence.call("NotebookEdit", json!({"notebook_path": &readme})),
        ],
        ["deny", "deny", "deny"]
    );
}

#[test]
fn a_call_with_no_path_is_denied() {
    let fence = Fence::new("wf-no-path");
    assert_eq!(fence.call("Write", json!({"content": "x"})), "deny");
}

#[test]
fn with_no_worktree_named_every_write_is_denied() {
    let fence = Fence::new("wf-no-env");
    let payload = json!({"cwd": &fence.tree, "tool_name": "Write", "tool_input": {"file_path": fence.tree.join("f")}});
    let out = run(&mut hook("worker-fence"), &payload.to_string());
    assert!(out.stdout.contains("\"deny\""), "{}", out.text());
}

#[test]
fn an_unreadable_payload_is_denied() {
    let out = run(&mut hook("worker-fence"), "{not json");
    assert!(out.stdout.contains("unreadable request"), "{}", out.text());
}

#[test]
fn a_file_write_carrying_a_review_marker_is_denied() {
    let fence = Fence::new("wf-marker");
    let path = fence.work.join("handoffs/body.md");
    let call =
        |content: String| fence.call("Write", json!({"file_path": &path, "content": content}));
    assert_eq!(
        call(format!("{} src/a.ts:10 #400\n", concat!("review-", "cut:"))),
        "deny"
    );
    assert_eq!(
        call(format!("{} src/a.ts:10\n", concat!("Review-", "Overrule:"))),
        "deny"
    );
    assert_eq!(
        call(format!("{} a:1\n", concat!("review\\-", "cut:"))),
        "deny"
    );
    assert_eq!(
        call(format!("{}\n: a:1\n", concat!("review-", "cut\\"))),
        "deny"
    );
    assert_eq!(
        call("name the review-cut marker without the colon\n".to_owned()),
        "none"
    );
}

#[test]
fn an_edit_that_removes_a_review_marker_is_allowed() {
    let fence = Fence::new("wf-marker-old");
    let path = fence.tree.join("f");
    let old = format!("{} a:1", concat!("review-", "cut:"));
    assert_eq!(
        fence.call(
            "Edit",
            json!({"file_path": &path, "old_string": old, "new_string": "the cut marker"})
        ),
        "none"
    );
    assert_eq!(
        fence.call(
            "Edit",
            json!({"file_path": &path, "old_string": "x", "new_string": old})
        ),
        "deny"
    );
    assert_eq!(
        fence.call(
            "MultiEdit",
            json!({"file_path": &path, "edits": [{"old_string": "x", "new_string": old}]})
        ),
        "deny"
    );
}

#[test]
fn a_notebook_cell_carrying_a_review_marker_is_denied() {
    let fence = Fence::new("wf-marker-nb");
    let path = fence.tree.join("n.ipynb");
    let marker = format!("{} a:1", concat!("review-", "cut:"));
    assert_eq!(
        fence.call(
            "NotebookEdit",
            json!({"notebook_path": &path, "new_source": marker})
        ),
        "deny"
    );
    assert_eq!(
        fence.call(
            "NotebookEdit",
            json!({"notebook_path": &path, "new_source": "the cut marker"})
        ),
        "none"
    );
}
