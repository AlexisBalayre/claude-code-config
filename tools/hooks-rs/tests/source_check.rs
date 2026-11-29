mod common;
use common::{hook, run, TempDir};
use std::path::Path;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn check(project: &Path) -> common::Output {
    run(hook("source-check").env("CLAUDE_PROJECT_DIR", project), "")
}

/// Copy the crate's compile inputs into `project`/tools/hooks-rs and return that dir.
fn copy_crate(project: &Path) -> std::path::PathBuf {
    let to = project.join("tools/hooks-rs");
    for name in [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "build.rs",
    ] {
        std::fs::create_dir_all(&to).unwrap();
        std::fs::copy(Path::new(CRATE).join(name), to.join(name)).unwrap();
    }
    let status = std::process::Command::new("cp")
        .args(["-R", &format!("{CRATE}/src"), to.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(status.success(), "copy src");
    to
}

#[test]
fn a_binary_built_from_the_checkout_passes_silently() {
    let out = check(&Path::new(CRATE).join("../.."));
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
}

#[test]
fn a_changed_source_file_fails_with_the_setup_line() {
    let project = TempDir::new("source-check-changed");
    let to = copy_crate(project.path());
    let main = to.join("src/main.rs");
    let text = std::fs::read_to_string(&main).unwrap();
    std::fs::write(&main, format!("{text}\n")).unwrap();
    let out = check(project.path());
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("bash scripts/setup.sh"),
        "{}",
        out.stderr
    );
}

#[test]
fn a_project_without_the_crate_passes_silently() {
    let project = TempDir::new("source-check-no-crate");
    let out = check(project.path());
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
}

#[test]
fn a_new_source_file_fails() {
    let project = TempDir::new("source-check-new-file");
    let to = copy_crate(project.path());
    std::fs::write(to.join("src/extra.rs"), "").unwrap();
    assert_eq!(check(project.path()).code, 1);
}

// An editor lock file such as Emacs's `.#main.rs` is a dangling symlink that cargo never reads.
#[test]
fn a_dangling_rs_symlink_passes_silently() {
    let project = TempDir::new("source-check-dangling");
    let to = copy_crate(project.path());
    std::os::unix::fs::symlink("user@host.1", to.join("src/.#main.rs")).unwrap();
    let out = check(project.path());
    assert_eq!((out.code, out.stderr.as_str()), (0, ""));
}
