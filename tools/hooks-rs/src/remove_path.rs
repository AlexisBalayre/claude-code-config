//! The lead's delete of the paths a worker's merge leaves behind, in the worker's worktree. It
//! runs outside the worker's sandbox, so a link on a path would take the delete anywhere. Each
//! path opens one component at a time without following a link, as `install-drafts` does.

use crate::common::in_worker;
use crate::install_drafts::{lead_tree, stopped};
use crate::nofollow::{Dir, Kind};
use std::path::{Path, PathBuf};
use std::process::exit;

const USAGE: &str = "usage: claude-hooks remove-path <handle>-<N> <path>...";

fn refuse(message: &str) -> ! {
    eprintln!("remove-path: {message}");
    exit(2)
}

/// Why `path` is not a path below the worktree root, or None.
pub(crate) fn shape(path: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-/".contains(c);
    let bad = path.is_empty()
        || path.starts_with('/')
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || !path.chars().all(plain);
    bad.then(|| {
        format!("{path:?} is not a path below the worktree root: letters, digits, . _ - and / only, no empty, . or .. part")
    })
}

/// Remove the file or link at `path` below `tree`; Ok(false) when it was already gone.
pub(crate) fn remove(tree: &Dir, path: &str) -> Result<bool, String> {
    let names: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let (last, dirs) = names.split_last().ok_or("an empty path")?;
    let mut at = PathBuf::from(tree.path(""));
    let mut held: Option<Dir> = None;
    for name in dirs {
        let parent = held.as_ref().unwrap_or(tree);
        at.push(name);
        match parent.enter(name, false) {
            Ok(Some(next)) => held = Some(next),
            Ok(None) => return Ok(false),
            Err(error) => return Err(stopped(parent, name, &at, Path::new(path), error)),
        }
    }
    let parent = held.as_ref().unwrap_or(tree);
    at.push(last);
    match parent
        .kind(last)
        .map_err(|e| format!("{}: {e}", at.display()))?
    {
        None => Ok(false),
        Some(Kind::Link | Kind::File) => parent.remove(last).map(|()| true),
        Some(_) => Err(format!(
            "{} is a folder or a special file; remove-path deletes files and links only",
            at.display()
        )),
    }
}

pub fn run(args: &[String]) {
    if in_worker() {
        refuse("run it as the lead, not in a worker session")
    }
    let Some((worker, paths)) = args.split_first().filter(|(_, paths)| !paths.is_empty()) else {
        eprintln!("{USAGE}");
        exit(2)
    };
    let (_, tree) = lead_tree(worker).unwrap_or_else(|reason| refuse(&reason));
    // Every shape before the first delete, so a refusal of one removes none.
    if let Some(reason) = paths.iter().find_map(|path| shape(path)) {
        refuse(&reason)
    }
    let root = Dir::root(
        tree.to_str()
            .unwrap_or_else(|| refuse("the worktree path is not UTF-8")),
    )
    .unwrap_or_else(|error| refuse(&format!("{}: {error}", tree.display())));
    for path in paths {
        match remove(&root, path) {
            Ok(true) => println!("removed {path}"),
            Ok(false) => println!("gone {path}"),
            Err(reason) => refuse(&reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{remove, shape};
    use crate::nofollow::Dir;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn the_walk_makes_nothing_and_follows_no_link() {
        let dir = std::env::temp_dir().join(format!("remove-path-walk-{}", std::process::id()));
        let (tree, outside) = (dir.join("tree"), dir.join("outside"));
        fs::create_dir_all(&tree).expect("create the tree");
        fs::create_dir_all(&outside).expect("create the outside");
        fs::write(outside.join("f"), "kept").expect("write outside");
        symlink(&outside, tree.join("d")).expect("plant the link");
        let root = Dir::root(&tree.display().to_string()).expect("open the tree");
        assert_eq!(remove(&root, "missing/f"), Ok(false));
        assert!(!tree.join("missing").exists());
        assert!(remove(&root, "d/f").is_err());
        assert!(outside.join("f").exists());
        assert!(shape("a/../b").is_some() && shape("a b").is_some() && shape("a/b").is_none());
        fs::remove_dir_all(&dir).expect("remove the directory");
    }
}
