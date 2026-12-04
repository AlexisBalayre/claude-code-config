//! The lead's install of the `.claude/` files a `worker-merge` leaves in a worker's worktree, from
//! the merge commit in the lead's store. It runs outside the worker's sandbox, so a link on a path
//! would take a write anywhere: each path opens one component at a time without following a link,
//! as `install-drafts` does, and a link entry in the commit's tree is refused.

use crate::common::{agent_work, worktree_pin};
use crate::install_drafts::{lead_tree, open_target, replace};
use crate::nofollow::Dir;
use crate::pinned::Pinned;
use crate::remove_path::{remove, shape};
use crate::worker_merge::read;
use std::io::Read;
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

/// Refuse a path whose file in the worktree is neither what the worker's branch held before the
/// merge (`head`'s blob) nor what this install writes: the worker's side of a clean merge may
/// carry a hunk the lead never read, which the install would write outside the sandbox.
fn guard(
    store: &Pinned,
    head: &str,
    path: &str,
    found: Option<std::fs::File>,
    planned: &Plan,
) -> Result<(), String> {
    let mut current = None;
    if let Some(mut file) = found {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|error| format!("{path}: {error}"))?;
        current = Some(bytes);
    }
    let held = store
        .command()
        .args(["cat-file", "blob", &format!("{head}:{path}")])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| out.stdout);
    let written = match planned {
        Plan::Install(_, bytes) => Some(bytes),
        Plan::Gone => None,
    };
    if current == held || current.as_ref() == written {
        return Ok(());
    }
    Err(format!(
        "{path} in the worktree is neither the worker's branch head's version nor the merge's: read it, then install it with install-drafts"
    ))
}

/// The commit id and the worker's head before the merge, and the paths the last merge for
/// `worker` left, from the record it keeps.
fn record(work: &Path, worker: &str) -> Result<(String, String, Vec<String>), String> {
    let file = work.join(format!("merge-left.{worker}"));
    let text = std::fs::read_to_string(&file).map_err(|error| {
        format!(
            "{}: {error}: run worker-merge {worker} first, and install after the worker takes its command",
            file.display()
        )
    })?;
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let ids: Vec<&str> = first.split(' ').collect();
    let hex = |id: &&str| id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit());
    let [id, head] = ids[..] else {
        return Err(format!(
            "{} does not start with two commit ids",
            file.display()
        ));
    };
    if !hex(&id) || !hex(&head) {
        return Err(format!(
            "{} does not start with two commit ids",
            file.display()
        ));
    }
    Ok((
        id.to_owned(),
        head.to_owned(),
        lines.map(str::to_owned).collect(),
    ))
}

pub fn run(worker: &str) {
    let (main, tree) = lead_tree(worker).unwrap_or_else(|reason| refuse(&reason));
    let work = agent_work(&main)
        .and_then(|work| std::path::absolute(work).ok())
        .unwrap_or_else(|| refuse("no state directory: set AGENT_WORK"));
    let (id, head, paths) = record(&work, worker).unwrap_or_else(|reason| refuse(&reason));
    // The worker has taken the merge: its branch is at the commit the files come from.
    let env = worktree_pin(&main, &tree).unwrap_or_else(|reason| refuse(&reason));
    let at = read(&tree, &env, &["rev-parse", "--verify", "HEAD"]).unwrap_or_default();
    if at != id {
        refuse(&format!(
            "the worktree's HEAD is {at:?}, not the merge {id}: install after the worker takes its command"
        ))
    }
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
        let found = open_target(&root, Path::new(path), false)
            .unwrap_or_else(|reason| refuse(&reason))
            .and_then(|target| target.current);
        guard(&store, &head, path, found, &planned).unwrap_or_else(|reason| refuse(&reason));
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
                replace(&root, &target, mode, true, &bytes)
                    .unwrap_or_else(|error| refuse(&format!("{path}: {error}")));
                println!("installed {path}");
            }
        }
    }
}
