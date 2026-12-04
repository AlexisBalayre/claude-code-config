//! The lead's install of the `.claude/` files a `worker-merge` leaves in a worker's worktree, from
//! the merge commit in the lead's store. It runs outside the worker's sandbox, so a link on a path
//! would take a write anywhere: each path opens one component at a time without following a link,
//! as `install-drafts` does, and a link entry in the commit's tree is refused.

use crate::common::agent_work;
use crate::install_drafts::{lead_tree, open_target, replace};
use crate::nofollow::Dir;
use crate::pinned::Pinned;
use crate::remove_path::{remove, shape};
use std::path::Path;
use std::process::exit;

fn refuse(message: &str) -> ! {
    eprintln!("worker-merge: {message}");
    exit(2)
}

/// What the commit's tree holds at one path.
enum Entry {
    Gone,
    Dir,
    File { executable: bool, blob: String },
}

/// The entry at `path` in the tree of `id`, or the reason it cannot be installed: a link or a
/// submodule.
fn entry(store: &Pinned, id: &str, path: &str) -> Result<Entry, String> {
    let listing = store
        .read(&["ls-tree", "-z", id, "--", path])
        .ok_or_else(|| format!("could not read {path} in commit {id}"))?;
    let Some(line) = listing.split('\0').find(|line| !line.is_empty()) else {
        return Ok(Entry::Gone);
    };
    let (head, _) = line.split_once('\t').unwrap_or((line, ""));
    let fields: Vec<&str> = head.split(' ').collect();
    match fields.as_slice() {
        ["040000", "tree", _] => Ok(Entry::Dir),
        ["100644", "blob", blob] | ["100755", "blob", blob] => Ok(Entry::File {
            executable: fields[0] == "100755",
            blob: (*blob).to_owned(),
        }),
        [mode, ..] => Err(format!(
            "{path} is a link or a special entry (mode {mode}) in commit {id}"
        )),
        [] => Err(format!("{path}: unreadable entry in commit {id}")),
    }
}

/// What the install does with one path, decided before any write.
enum Plan {
    Install(bool, Vec<u8>),
    Gone,
}

fn plan(store: &Pinned, id: &str, path: &str) -> Result<Plan, String> {
    // A link on a leading component hides the path from ls-tree, so each one is read.
    let parts: Vec<&str> = path.split('/').collect();
    for end in 1..parts.len() {
        match entry(store, id, &parts[..end].join("/"))? {
            Entry::Dir => {}
            Entry::Gone => return Ok(Plan::Gone),
            Entry::File { .. } => {
                return Err(format!("{path} lies below a file in commit {id}"));
            }
        }
    }
    match entry(store, id, path)? {
        Entry::Gone => Ok(Plan::Gone),
        Entry::Dir => Err(format!("{path} is a folder in commit {id}")),
        Entry::File { executable, blob } => {
            let out = store
                .command()
                .args(["cat-file", "blob", &blob])
                .output()
                .map_err(|error| format!("git: {error}"))?;
            if !out.status.success() {
                return Err(format!("could not read the content of {path}"));
            }
            Ok(Plan::Install(executable, out.stdout))
        }
    }
}

/// The paths the last merge for `worker` left, with its commit id, from the record it keeps.
fn record(work: &Path, worker: &str) -> Result<(String, Vec<String>), String> {
    let file = work.join(format!("merge-left.{worker}"));
    let text = std::fs::read_to_string(&file).map_err(|error| {
        format!(
            "{}: {error}: run worker-merge {worker} first, and install after the worker takes its command",
            file.display()
        )
    })?;
    let mut lines = text.lines();
    let id = lines.next().unwrap_or_default().to_owned();
    if id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "{} does not start with a commit id",
            file.display()
        ));
    }
    Ok((id, lines.map(str::to_owned).collect()))
}

pub fn run(worker: &str) {
    let (main, tree) = lead_tree(worker).unwrap_or_else(|reason| refuse(&reason));
    let work = agent_work(&main)
        .and_then(|work| std::path::absolute(work).ok())
        .unwrap_or_else(|| refuse("no state directory: set AGENT_WORK"));
    let (id, paths) = record(&work, worker).unwrap_or_else(|reason| refuse(&reason));
    if paths.is_empty() {
        println!("nothing left under .claude/ by the last merge");
        return;
    }
    if let Some(reason) = paths.iter().find_map(|path| shape(path)) {
        refuse(&reason)
    }
    let store = Pinned::new(&main.join(".git"), &work)
        .unwrap_or_else(|| refuse("could not set up the lead's store"));
    let root = Dir::root(
        tree.to_str()
            .unwrap_or_else(|| refuse("the worktree path is not UTF-8")),
    )
    .unwrap_or_else(|error| refuse(&format!("{}: {error}", tree.display())));
    // Every entry and target before the first write, so a refusal installs nothing.
    let mut plans = Vec::new();
    for path in &paths {
        let planned = plan(&store, &id, path).unwrap_or_else(|reason| refuse(&reason));
        if let Plan::Install(..) = planned {
            open_target(&root, Path::new(path), false).unwrap_or_else(|reason| refuse(&reason));
        }
        plans.push((path, planned));
    }
    for (path, planned) in plans {
        match planned {
            Plan::Gone => match remove(&root, path) {
                Ok(_) => println!("gone {path}"),
                Err(reason) => refuse(&reason),
            },
            Plan::Install(executable, bytes) => {
                let target = open_target(&root, Path::new(path), true)
                    .unwrap_or_else(|reason| refuse(&reason));
                let Some(target) = target else {
                    refuse(&format!("{path} could not be made"))
                };
                let mode = if executable { 0o755 } else { 0o644 };
                replace(&root, &target, mode, &bytes)
                    .unwrap_or_else(|error| refuse(&format!("{path}: {error}")));
                println!("installed {path}");
            }
        }
    }
}
