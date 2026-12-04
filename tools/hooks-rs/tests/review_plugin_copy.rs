//! While the template's CI and workers still read `.claude/`, `plugins/review` is a copy of it.
//! Delete this file in the change that moves the originals into the plugin.

use std::fs;
use std::path::{Path, PathBuf};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Every file under `dir`, as a path relative to it.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).expect("read a folder") {
            let path = entry.expect("read an entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.push(path.strip_prefix(dir).expect("under the folder").to_owned());
            }
        }
    }
    found.sort();
    found
}

fn same(original: &str, copy: &str, only: impl Fn(&Path) -> bool) {
    let (original, copy) = (Path::new(ROOT).join(original), Path::new(ROOT).join(copy));
    let wanted: Vec<PathBuf> = files(&original).into_iter().filter(|p| only(p)).collect();
    assert_eq!(
        wanted,
        files(&copy),
        "{} and {} differ in files",
        original.display(),
        copy.display()
    );
    for file in wanted {
        assert!(
            fs::read(original.join(&file)).expect("read the original")
                == fs::read(copy.join(&file)).expect("read the copy"),
            "{} differs from its copy: copy it again",
            original.join(&file).display()
        );
    }
}

#[test]
fn the_skills_are_copied_byte_for_byte() {
    for skill in ["pr-ci-review", "review-retro"] {
        same(
            &format!(".claude/skills/{skill}"),
            &format!("plugins/review/skills/{skill}"),
            |_| true,
        );
    }
}

#[test]
fn the_reviewers_are_copied_byte_for_byte() {
    same(".claude/agents", "plugins/review/agents", |path| {
        path.to_string_lossy().starts_with("review-")
    });
}
