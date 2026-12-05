mod common;
use common::{hook, run, TempDir};
use std::path::Path;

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
fn a_different_tag_warns_and_exits_zero() {
    let (dir, pin) = project("pin-check-differs", Some("v1.20.0\n"), "v1.21.0\n");
    let out = check(dir.path(), &pin);
    assert_eq!(out.code, 0);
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
    assert_eq!(out.code, 0);
    assert!(out.stderr.contains("no readable tag"), "{}", out.stderr);
}

#[test]
fn a_missing_binary_warns() {
    let (dir, pin) = project("pin-check-no-bin", Some("v1.21.0\n"), "v1.21.0\n");
    std::fs::remove_file(dir.path().join(".claude/bin/claude-hooks")).unwrap();
    let out = check(dir.path(), &pin);
    assert_eq!(out.code, 0);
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
    assert_eq!(out.code, 0);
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
    assert_eq!(out.code, 0);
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
    assert_eq!(out.code, 0);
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
