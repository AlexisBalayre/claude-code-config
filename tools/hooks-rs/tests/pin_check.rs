mod common;
use common::{git, hook, is_a_copy, isolated, run, write, TempDir, PIN_CHECK};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn check(project: &Path, pin: &Path) -> common::Output {
    run(
        hook("pin-check")
            .arg(pin)
            .env("CLAUDE_PROJECT_DIR", project),
        "",
    )
}

/// A project with a binary and a tag file, and a PIN file beside it, and the PIN's path.
fn project(name: &str, tag: Option<&str>, pin: &str) -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new(name);
    let bin = dir.path().join(".claude/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("claude-hooks"), "").unwrap();
    if let Some(tag) = tag {
        std::fs::write(bin.join("claude-hooks.tag"), tag).unwrap();
    }
    let pin_path = dir.path().join("PIN");
    std::fs::write(&pin_path, pin).unwrap();
    (dir, pin_path)
}

#[test]
fn a_matching_tag_is_silent() {
    let (dir, pin) = project("pin-check-match", Some("v1.21.0\n"), "v1.21.0\n");
    let out = check(dir.path(), &pin);
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
}

#[test]
fn a_different_tag_warns_and_exits_one() {
    let (dir, pin) = project("pin-check-differs", Some("v1.20.0\n"), "v1.21.0\n");
    let out = check(dir.path(), &pin);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("is v1.20.0") && out.stderr.contains("pins v1.21.0"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_missing_tag_file_warns() {
    let (dir, pin) = project("pin-check-no-tag", None, "v1.21.0\n");
    let out = check(dir.path(), &pin);
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("no readable tag"), "{}", out.stderr);
}

#[test]
fn a_missing_binary_warns() {
    let (dir, pin) = project("pin-check-no-bin", Some("v1.21.0\n"), "v1.21.0\n");
    std::fs::remove_file(dir.path().join(".claude/bin/claude-hooks")).unwrap();
    let out = check(dir.path(), &pin);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("no .claude/bin/claude-hooks"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_missing_pin_path_warns() {
    let (dir, _) = project("pin-check-no-pin", Some("v1.21.0\n"), "v1.21.0\n");
    let out = check(dir.path(), &dir.path().join("absent/PIN"));
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("not a one-line release tag"),
        "{}",
        out.stderr
    );
}

#[test]
fn an_unreadable_pin_path_warns() {
    let (dir, _) = project("pin-check-dir-pin", Some("v1.21.0\n"), "v1.21.0\n");
    let out = check(dir.path(), dir.path());
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("not a one-line release tag"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_multi_line_pin_is_not_a_tag() {
    let (dir, pin) = project(
        "pin-check-two-lines",
        Some("v1.21.0\n"),
        "v1.21.0\nv1.22.0\n",
    );
    let out = check(dir.path(), &pin);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("not a one-line release tag"),
        "{}",
        out.stderr
    );
}

#[test]
fn no_argument_is_a_usage_error() {
    let dir = TempDir::new("pin-check-usage");
    let out = run(hook("pin-check").env("CLAUDE_PROJECT_DIR", dir.path()), "");
    assert_eq!(out.code, 2);
}

fn plugin() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/guards")
}

/// Run the command the guards plugin wires at every `SessionStart` for `project`, as a session
/// there does, with the built binary installed and `tag` beside it.
fn session_start(project: &Path, tag: Option<&str>) -> common::Output {
    let text = std::fs::read_to_string(plugin().join("hooks/hooks.json")).expect("read the hooks");
    let json: Value = serde_json::from_str(&text).expect("parse the hooks");
    let command = json["hooks"]["SessionStart"]
        .as_array()
        .expect("a list")
        .iter()
        .filter(|entry| entry["matcher"].is_null())
        .flat_map(|entry| entry["hooks"].as_array().expect("a list"))
        .filter_map(|hook| hook["command"].as_str())
        .find(|command| command.contains("pin-check"))
        .expect("the plugin runs pin-check at every SessionStart");
    assert_eq!(command, PIN_CHECK);
    let bin = project.join(".claude/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_claude-hooks"), bin.join("claude-hooks"))
        .unwrap();
    if let Some(tag) = tag {
        write(&bin.join("claude-hooks.tag"), tag);
    }
    let mut sh = isolated("/bin/sh");
    sh.args(["-c", command])
        .current_dir(project)
        .env("CLAUDE_PROJECT_DIR", project)
        .env("CLAUDE_PLUGIN_ROOT", plugin());
    run(&mut sh, "")
}

fn pinned() -> String {
    std::fs::read_to_string(plugin().join("PIN")).expect("read the PIN")
}

/// A new repository with one commit, in `dir`.
fn repository(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "a"]);
}

/// A linked worktree of a new repository under `dir`.
fn linked_worktree(dir: &Path) -> PathBuf {
    let main = dir.join("main");
    repository(&main);
    git(&main, &["worktree", "add", "-q", ".worktrees/w"]);
    main.join(".worktrees/w")
}

fn assert_silent(out: &common::Output) {
    assert_eq!((out.code, out.text().as_str()), (0, ""));
}

fn assert_warns(out: &common::Output, problem: &str) {
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr.contains(problem) && out.stderr.contains("scripts/claude-hooks-setup"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_session_on_the_pinned_binary_hears_nothing() {
    if is_a_copy() {
        return;
    }
    let dir = TempDir::new("pin-hook-match");
    repository(dir.path());
    assert_silent(&session_start(dir.path(), Some(&pinned())));
}

#[test]
fn a_session_with_no_tag_is_warned() {
    if is_a_copy() {
        return;
    }
    let dir = TempDir::new("pin-hook-no-tag");
    repository(dir.path());
    assert_warns(&session_start(dir.path(), None), "no readable tag");
}

#[test]
fn a_session_on_another_release_is_warned() {
    if is_a_copy() {
        return;
    }
    let dir = TempDir::new("pin-hook-differs");
    repository(dir.path());
    assert_warns(&session_start(dir.path(), Some("v0.0.1\n")), "is v0.0.1");
}

#[test]
fn a_linked_worktree_with_no_tag_is_silent() {
    if is_a_copy() {
        return;
    }
    let dir = TempDir::new("pin-hook-worktree");
    assert_silent(&session_start(&linked_worktree(dir.path()), None));
}

#[test]
fn a_linked_worktree_on_another_release_is_warned() {
    if is_a_copy() {
        return;
    }
    let dir = TempDir::new("pin-hook-worktree-differs");
    let out = session_start(&linked_worktree(dir.path()), Some("v0.0.1\n"));
    assert_warns(&out, "is v0.0.1");
}

#[test]
fn a_submodule_with_no_tag_is_warned() {
    if is_a_copy() {
        return;
    }
    let dir = TempDir::new("pin-hook-submodule");
    let (library, main) = (dir.path().join("library"), dir.path().join("main"));
    repository(&library);
    repository(&main);
    let allow = "protocol.file.allow=always";
    let url = library.to_str().expect("a UTF-8 path");
    git(&main, &["-c", allow, "submodule", "add", "-q", url, "sub"]);
    assert_warns(&session_start(&main.join("sub"), None), "no readable tag");
}

#[test]
fn a_project_with_the_crate_and_no_tag_is_silent() {
    if is_a_copy() {
        return;
    }
    let dir = TempDir::new("pin-hook-crate");
    repository(dir.path());
    std::fs::create_dir_all(dir.path().join("tools/hooks-rs")).unwrap();
    assert_silent(&session_start(dir.path(), None));
}

#[test]
fn a_project_with_the_crate_on_another_release_is_warned() {
    if is_a_copy() {
        return;
    }
    let dir = TempDir::new("pin-hook-crate-differs");
    repository(dir.path());
    std::fs::create_dir_all(dir.path().join("tools/hooks-rs")).unwrap();
    assert_warns(&session_start(dir.path(), Some("v0.0.1\n")), "is v0.0.1");
}
