//! The lead's install of approved protected-file drafts into a worker's worktree. It runs outside
//! the worker's sandbox, so a link on a target's path would take a write anywhere. Each target
//! opens one component at a time without following a link, so a worker still running cannot
//! redirect a write by planting one between a check and the write.

use crate::common::{agent_work, anchor_here, in_worker, main_pin, pin};
use crate::nofollow::Dir;
use crate::worker_merge::{is_link, worktree_of};
use crate::worker_permission::issue_of;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::exit;

const USAGE: &str = "usage: claude-hooks install-drafts <handle>-<N> <copy-dir>";

fn refuse(message: &str) -> ! {
    eprintln!("install-drafts: {message}");
    exit(2)
}

fn failed(path: &Path, error: std::io::Error) -> ! {
    refuse(&format!("{}: {error}", path.display()))
}

/// Every file under `dir`, as a path from `root`. A link in the copy is refused, as it would
/// install a file nobody read.
fn files_under(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|error| failed(dir, error)) {
        let entry = entry.unwrap_or_else(|error| failed(dir, error));
        let path = entry.path();
        let kind = entry
            .file_type()
            .unwrap_or_else(|error| failed(&path, error));
        if kind.is_dir() {
            files_under(root, &path, files)
        } else if kind.is_file() && !is_link(&entry.metadata().unwrap_or_else(|e| failed(&path, e)))
        {
            files.extend(path.strip_prefix(root).map(Path::to_path_buf));
        } else {
            refuse(&format!(
                "{} in the copy is a link or a special file",
                path.display()
            ))
        }
    }
}

/// The refusal for what stopped the open of `name` in `dir`, on the way to `file`.
fn stopped(dir: &Dir, name: &str, at: &Path, file: &Path, error: std::io::Error) -> String {
    match error.raw_os_error() {
        Some(libc::ELOOP | libc::ENOTDIR | libc::EISDIR | libc::ENXIO) if dir.is_link(name) => {
            format!(
                "{} is a link, which the install would write through",
                at.display()
            )
        }
        Some(libc::ELOOP | libc::ENOTDIR | libc::EISDIR | libc::ENXIO) => {
            format!("{} is in the way of {}", at.display(), file.display())
        }
        _ => format!("{}: {error}", at.display()),
    }
}

/// Open the target `file` below `tree` one component at a time, following no link: a worker that
/// is still running can swap one in at any moment, so no check stands in for the open itself.
/// With `make`, a missing directory and file are made, and the flag says the file is new; without
/// it, None when a part is missing and nothing is made. A file with a second hard link is refused.
fn open_target(tree: &Dir, file: &Path, make: bool) -> Result<Option<(File, bool)>, String> {
    let names: Vec<&str> = file
        .components()
        .map(|part| part.as_os_str().to_str())
        .collect::<Option<_>>()
        .ok_or_else(|| format!("{} is not UTF-8", file.display()))?;
    let (last, dirs) = names.split_last().ok_or("an empty target path")?;
    let mut at = PathBuf::from(&tree.path(""));
    let mut held: Option<Dir> = None;
    for name in dirs {
        let parent = held.as_ref().unwrap_or(tree);
        at.push(name);
        match parent.enter(name, make) {
            Ok(Some(next)) => held = Some(next),
            Ok(None) => return Ok(None),
            Err(error) => return Err(stopped(parent, name, &at, file, error)),
        }
    }
    let parent = held.as_ref().unwrap_or(tree);
    at.push(last);
    let mut created = false;
    let mut opened = parent.open(last, libc::O_RDWR);
    if make
        && opened
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::NotFound)
    {
        created = true;
        opened = parent.open(last, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL);
    }
    let opened = match opened {
        Ok(opened) => opened,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(stopped(parent, last, &at, file, error)),
    };
    let found = opened
        .metadata()
        .map_err(|e| format!("{}: {e}", at.display()))?;
    if found.nlink() > 1 {
        return Err(format!(
            "{} is a link, which the install would write through",
            at.display()
        ));
    }
    if !found.is_file() {
        return Err(format!(
            "{} is in the way of {}",
            at.display(),
            file.display()
        ));
    }
    Ok(Some((opened, created)))
}

/// Add the execute bits of the draft `from` to the open target `to`, and clear none: a draft a
/// file tool wrote has lost them.
fn add_execute_bits(from: &Path, to: &File) -> std::io::Result<()> {
    let wanted = fs::metadata(from)?.permissions().mode() & 0o111;
    let mode = to.metadata()?.permissions().mode();
    if mode & wanted != wanted {
        to.set_permissions(fs::Permissions::from_mode(mode | wanted))?;
    }
    Ok(())
}

/// Whether `dir`, a resolved path, is `holder` or lies under it, by identity: macOS folds case.
fn lies_under(dir: &Path, holder: &Path) -> bool {
    let Ok(holder) = fs::metadata(holder) else {
        return false;
    };
    dir.ancestors().any(|ancestor| {
        fs::metadata(ancestor)
            .is_ok_and(|found| (found.dev(), found.ino()) == (holder.dev(), holder.ino()))
    })
}

pub fn run(args: &[String]) {
    if in_worker() {
        refuse("run it as the lead, not in a worker session")
    }
    let [worker, copy] = args else {
        eprintln!("{USAGE}");
        exit(2)
    };
    let Some(issue) = issue_of(worker) else {
        refuse(&format!("the worker name must be <handle>-<N>, a lowercase handle and an issue number (got '{worker}')"))
    };
    let main = match anchor_here().unwrap_or_else(|reason| refuse(&reason)) {
        Some((main, None)) => main,
        _ => refuse("run it from the main checkout, not inside .worktrees/"),
    };
    pin(main_pin(&main).unwrap_or_else(|reason| refuse(&reason)));
    let tree =
        worktree_of(&main, &format!("issue-{issue}")).unwrap_or_else(|reason| refuse(&reason));

    // Without its trailing slash, which would make the link test follow the link.
    let copy: PathBuf = Path::new(copy).components().collect();
    let found = copy
        .symlink_metadata()
        .unwrap_or_else(|error| failed(&copy, error));
    if found.is_symlink() {
        refuse(&format!(
            "{} is a link; install the copy you read",
            copy.display()
        ))
    }
    let copy = copy
        .canonicalize()
        .unwrap_or_else(|error| failed(&copy, error));
    let work = agent_work(&main).unwrap_or_else(|| refuse("no state directory: set AGENT_WORK"));
    for (holder, name) in [
        (work.join("handoffs"), "handoffs/"),
        (tree.clone(), "the worktree"),
    ] {
        if lies_under(&copy, &holder) {
            refuse(&format!(
                "{} is under {name}, which the worker can rewrite; install the copy you read",
                copy.display()
            ))
        }
    }
    // The worker's sandbox denies the state directory outside handoffs/ (bar its
    // WORKER_ALLOWED_WRITES paths), so a copy staged there is one it could not change after the
    // lead read it.
    if !copy
        .parent()
        .is_some_and(|parent| lies_under(parent, &work))
    {
        refuse(&format!(
            "{} is not below the state directory {}; stage the copy there",
            copy.display(),
            work.display()
        ))
    }
    let root = Dir::root(
        tree.to_str()
            .unwrap_or_else(|| refuse("the worktree path is not UTF-8")),
    )
    .unwrap_or_else(|error| failed(&tree, error));
    let mut files = Vec::new();
    files_under(&copy, &copy, &mut files);
    files.sort();
    if files.is_empty() {
        refuse(&format!("{} holds no file to install", copy.display()))
    }
    // All targets and drafts before the first write, so a refusal installs nothing.
    let mut drafts = Vec::new();
    for file in files {
        if file
            .components()
            .any(|part| part.as_os_str() == "dot-claude")
        {
            refuse(&format!(
                "{} still spells .claude as dot-claude; rename the directory in the copy",
                file.display()
            ))
        }
        let from = copy.join(&file);
        let bytes = fs::read(&from).unwrap_or_else(|error| failed(&from, error));
        open_target(&root, &file, false).unwrap_or_else(|reason| refuse(&reason));
        drafts.push((file, bytes));
    }

    for (file, bytes) in drafts {
        let (from, to) = (copy.join(&file), tree.join(&file));
        let target = open_target(&root, &file, true).unwrap_or_else(|reason| refuse(&reason));
        let Some((mut out, created)) = target else {
            refuse(&format!("{} could not be made", to.display()))
        };
        // An existing target keeps its mode and gains the draft's execute bits, a new one takes
        // the draft's mode.
        let written = if created {
            let mode = fs::metadata(&from).map(|found| found.permissions());
            mode.and_then(|mode| out.set_permissions(mode))
                .and_then(|()| out.write_all(&bytes))
        } else {
            out.set_len(0)
                .and_then(|()| out.write_all(&bytes))
                .and_then(|()| add_execute_bits(&from, &out))
        };
        written.unwrap_or_else(|error| failed(&to, error));
        let mut back = Vec::new();
        let read = out
            .seek(SeekFrom::Start(0))
            .and_then(|_| out.read_to_end(&mut back));
        read.unwrap_or_else(|error| failed(&to, error));
        if back != bytes {
            refuse(&format!("{} differs from the copy", to.display()))
        }
        println!("installed {}", to.display());
    }
}

#[cfg(test)]
mod tests {
    use super::open_target;
    use crate::nofollow::Dir;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    /// The write pass opens with `make` set: a link standing on the path is refused there too, and
    /// nothing is made through it.
    #[test]
    fn the_write_open_makes_nothing_through_a_link() {
        let base = std::env::temp_dir().join(format!("open-target-{}", std::process::id()));
        let (tree, outside) = (base.join("tree"), base.join("outside"));
        fs::create_dir_all(&tree).expect("create the tree");
        fs::create_dir_all(&outside).expect("create the outside");
        symlink(&outside, tree.join("d")).expect("plant the link");
        let root = Dir::root(&tree.display().to_string()).expect("open the tree");
        for file in ["d/f", "d/sub/f"] {
            let refused = open_target(&root, Path::new(file), true);
            assert!(refused.is_err_and(|reason| reason.contains("is a link")));
        }
        assert_eq!(fs::read_dir(&outside).expect("list").count(), 0);
        fs::remove_dir_all(&base).expect("remove the directory");
    }
}
