//! The lead's install of approved protected-file drafts into a worker's worktree. It runs outside
//! the worker's sandbox, so a link on a target's path would take a write anywhere. The checks hold
//! for a worker that waits meanwhile: a live one can plant a link between a check and its write.

use crate::common::{agent_work, anchor_here, in_worker, main_pin, pin};
use crate::worker_merge::{is_link, worktree_of};
use crate::worker_permission::issue_of;
use std::fs;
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

/// Refuse the target `file` of the worktree `tree` when a component of its path is a link, or
/// what stands there would stop the write halfway through the install.
fn check_target(tree: &Path, file: &Path) {
    let mut at = tree.to_path_buf();
    let mut parts = file.components().peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        let found = match at.symlink_metadata() {
            Ok(found) => found,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => failed(&at, error),
        };
        if is_link(&found) {
            refuse(&format!(
                "{} is a link, which the install would write through",
                at.display()
            ))
        }
        let wanted = if parts.peek().is_some() {
            found.is_dir()
        } else {
            found.is_file()
        };
        if !wanted {
            refuse(&format!(
                "{} is in the way of {}",
                at.display(),
                file.display()
            ))
        }
    }
}

/// Add the execute bits of the draft `from` to the installed `to`, and clear none: a draft a file
/// tool wrote has lost them.
fn add_execute_bits(from: &Path, to: &Path) -> std::io::Result<()> {
    let wanted = fs::metadata(from)?.permissions().mode() & 0o111;
    let mode = fs::metadata(to)?.permissions().mode();
    if mode & wanted != wanted {
        fs::set_permissions(to, fs::Permissions::from_mode(mode | wanted))?;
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
        check_target(&tree, &file);
        let from = copy.join(&file);
        let bytes = fs::read(&from).unwrap_or_else(|error| failed(&from, error));
        let to = tree.join(&file);
        if to.exists() {
            let opened = fs::OpenOptions::new().write(true).open(&to);
            opened.unwrap_or_else(|error| failed(&to, error));
        }
        drafts.push((file, bytes));
    }

    for (file, bytes) in drafts {
        let (from, to) = (copy.join(&file), tree.join(&file));
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|error| failed(parent, error));
        }
        // An existing target keeps its mode and gains the draft's execute bits, a new one takes
        // the draft's mode.
        let written = if to.exists() {
            fs::write(&to, &bytes).and_then(|()| add_execute_bits(&from, &to))
        } else {
            fs::copy(&from, &to).map(drop)
        };
        written.unwrap_or_else(|error| failed(&to, error));
        if fs::read(&to).unwrap_or_else(|error| failed(&to, error)) != bytes {
            refuse(&format!("{} differs from the copy", to.display()))
        }
        println!("installed {}", to.display());
    }
}
