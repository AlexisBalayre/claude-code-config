//! The lead's merge of origin's trunk into a worker's worktree, for a merge the worker's sandbox
//! stops. git runs here outside that sandbox, on files the worker writes: the checks hold for a
//! worker that waits meanwhile, since a live one can rewrite what they read.

use crate::common::{agent_work, anchor_here, main_pin, pin, worktree_pin, Config, GitEnv};
use crate::pinned::{self, Pinned};
use crate::ready_check::sha7;
use crate::worker_launch::belongs_to;
use crate::worker_permission::issue_of;
use std::collections::HashSet;
use std::fs::Metadata;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Output, Stdio};

const USAGE: &str = "usage: claude-hooks worker-merge <handle>-<N>";

const UNFINISHED: [&str; 5] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge",
    "rebase-apply",
];

fn refuse(message: &str) -> ! {
    eprintln!("worker-merge: {message}");
    exit(2)
}

fn paths(listing: &str) -> impl Iterator<Item = &str> {
    listing.split('\0').filter(|path| !path.is_empty())
}

pub(crate) fn worktree_of(main: &Path, key: &str) -> Result<PathBuf, String> {
    let holder = main.join(".worktrees");
    let found: Vec<PathBuf> = std::fs::read_dir(&holder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| belongs_to(name, key))
        })
        .map(|entry| entry.path())
        .collect();
    match found.as_slice() {
        [tree] => Ok(tree.clone()),
        [] => Err(format!("no worktree for {key} under {}", holder.display())),
        _ => Err(format!(
            "several worktrees for {key} under {}",
            holder.display()
        )),
    }
}

/// A worker can record a conflict's resolution in the shared rr-cache, which rerere would apply
/// to this merge, and plant links in the shared .git, which the gc a merge starts writes through.
fn tree_git(tree: &Path, env: &GitEnv) -> Command {
    let mut command = pinned::git();
    command
        .arg("-C")
        .arg(tree)
        .args(["-c", "rerere.enabled=false"])
        .args(["-c", "submodule.recurse=false"])
        // Before git 2.29 a merge runs gc itself, which only gc.auto stops.
        .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
        .envs(env.iter().map(|(key, value)| (key, value)));
    command
}

fn ran(command: &mut Command) -> Output {
    command
        .output()
        .unwrap_or_else(|error| refuse(&format!("git: {error}")))
}

fn read(tree: &Path, env: &GitEnv, args: &[&str]) -> Result<String, String> {
    let out = ran(tree_git(tree, env).args(args));
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim_end()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .trim_end_matches('\n')
        .to_owned())
}

/// What `git status` lists in the worktree, a nested repository's own changes left out.
fn changes(tree: &Path, env: &GitEnv) -> Result<String, String> {
    let status = [
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--ignore-submodules=dirty",
    ];
    read(tree, env, &status)
}

/// A merge can fail after git has written the trunk's files, as when signing its commit fails.
/// Put the worktree, clean before the merge, back, and say what could not be.
fn roll_back(tree: &Path, env: &GitEnv) -> Result<(), String> {
    let left = || -> Result<Option<String>, String> {
        let open = read(
            tree,
            env,
            &["rev-parse", "--quiet", "--verify", "MERGE_HEAD"],
        )
        .is_ok();
        let changed = changes(tree, env)?;
        Ok((open || !changed.is_empty()).then_some(changed))
    };
    if left()?.is_none() {
        return Ok(());
    }
    let reset = read(tree, env, &["reset", "--quiet", "--merge", "HEAD"]);
    // A reset can restore the files and then fail on the branch's ref, which never moved.
    let Some(changed) = left()? else {
        return Ok(());
    };
    Err(format!(
        "{} still holds the failed merge:\n{changed}\n{}",
        tree.display(),
        reset.err().unwrap_or_default()
    ))
}

/// A symbolic link, or a file with a second name: a write through either lands elsewhere too.
pub(crate) fn is_link(found: &Metadata) -> bool {
    found.is_symlink() || (found.is_file() && found.nlink() > 1)
}

/// Refuse a symbolic or hard link: git appends to a reflog and rewrites a message file in place,
/// so a link there would have it write a file of the worker's choice.
fn refuse_link(path: &Path) {
    let Ok(found) = path.symlink_metadata() else {
        return;
    };
    if is_link(&found) {
        refuse(&format!(
            "{} is a link, which git would write through",
            path.display()
        ))
    }
}

fn refuse_links_under(dir: &Path) {
    let entries = std::fs::read_dir(dir)
        .unwrap_or_else(|error| refuse(&format!("{}: {error}", dir.display())));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| refuse(&format!("{}: {error}", dir.display())))
            .path();
        refuse_link(&path);
        if path.is_dir() {
            refuse_links_under(&path)
        }
    }
}

fn blob_id(tree: &Path, env: &GitEnv, bytes: &[u8]) -> Option<String> {
    let mut child = tree_git(tree, env)
        .args(["hash-object", "--no-filters", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(bytes).ok()?;
    let out = child.wait_with_output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

/// Whether the worktree holds `path` as the commit `head` does: the same kind, executable bit and
/// bytes, or nothing where `head` has nothing.
fn installed(pinned: &Pinned, tree: &Path, env: &GitEnv, head: &str, path: &str) -> bool {
    // A lossy name finds nothing on either side, which would pass.
    if path.contains(char::REPLACEMENT_CHARACTER) {
        return false;
    }
    let Some(entry) = pinned.read(&["--literal-pathspecs", "ls-tree", "-z", head, "--", path])
    else {
        return false;
    };
    let disk = tree.join(path);
    let found = disk.symlink_metadata();
    let mut fields = entry.split([' ', '\t']);
    let (Some(mode), Some(_), Some(id)) = (fields.next(), fields.next(), fields.next()) else {
        return found.is_err();
    };
    // A linked parent would show a file from somewhere else.
    let linked = Path::new(path)
        .ancestors()
        .skip(1)
        .any(|parent| tree.join(parent).is_symlink());
    let Ok(found) = found else {
        return false;
    };
    let executable = found.permissions().mode() & 0o100 != 0;
    let bytes = match mode {
        "040000" => return !linked && found.is_dir(),
        "120000" => std::fs::read_link(&disk)
            .ok()
            .map(|target| target.as_os_str().as_bytes().to_vec()),
        "100644" | "100755" if found.is_file() && executable == (mode == "100755") => {
            std::fs::read(&disk).ok()
        }
        _ => None,
    };
    !linked
        && bytes
            .and_then(|bytes| blob_id(tree, env, &bytes))
            .as_deref()
            == Some(id)
}

/// Of the paths the merge writes, those where the worktree holds something `head` does not track:
/// an ignored file, which a merge can overwrite without a word.
fn overwritten<'a>(
    pinned: &Pinned,
    tree: &Path,
    head: &str,
    written: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let untracked = |path: &Path| {
        let name = path.to_string_lossy();
        pinned
            .read(&["--literal-pathspecs", "ls-tree", head, "--", &name])
            .is_none_or(|entry| entry.is_empty())
    };
    written
        .filter(|written| {
            Path::new(written)
                .ancestors()
                .enumerate()
                .filter(|(_, path)| !path.as_os_str().is_empty())
                .any(|(depth, path)| {
                    tree.join(path)
                        .symlink_metadata()
                        // A directory above an added file is where git puts it.
                        .is_ok_and(|found| (depth == 0 || !found.is_dir()) && untracked(path))
                })
        })
        .map(str::to_owned)
        .collect()
}

pub fn run(args: &[String]) {
    if std::env::var_os("AGENT_WORKER").is_some_and(|worker| !worker.is_empty()) {
        refuse("run it as the lead, not in a worker session")
    }
    let [worker] = args else {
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
    let config = Config::load(&main);
    let or_default = |key: &str, default: &str| {
        Some(config.get(key))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| default.into())
    };
    let trunk = or_default("GIT_TRUNK", "main");
    let prefix = or_default("WORKTREE_BRANCH_PREFIX", "feature");
    let key = format!("issue-{issue}");
    let tree = worktree_of(&main, &key).unwrap_or_else(|reason| refuse(&reason));
    let env = worktree_pin(&main, &tree).unwrap_or_else(|reason| refuse(&reason));
    let common = main.join(".git");

    // Any other branch, the trunk above all, is not this worker's to move.
    let checked_out = ran(tree_git(&tree, &env).args(["symbolic-ref", "--quiet", "HEAD"]));
    let reference = String::from_utf8_lossy(&checked_out.stdout)
        .trim_end()
        .to_owned();
    let Some(branch) = reference.strip_prefix("refs/heads/").filter(|branch| {
        branch
            .strip_prefix(&format!("{prefix}/"))
            .is_some_and(|name| belongs_to(name, &key))
    }) else {
        refuse(&format!(
            "HEAD of {} is not on a {prefix}/{key} branch (it names '{reference}')",
            tree.display()
        ))
    };

    let admin = env
        .iter()
        .find(|(key, _)| key == "GIT_DIR")
        .map(|(_, dir)| PathBuf::from(dir))
        .unwrap_or_else(|| refuse("the worktree has no git directory"));
    refuse_link(&admin);
    refuse_links_under(&admin);
    for top in [common.clone(), common.join("logs")] {
        let mut at = top;
        refuse_link(&at);
        for part in Path::new(&reference).components() {
            at.push(part);
            refuse_link(&at);
        }
    }
    if let Some(file) = UNFINISHED
        .iter()
        .find(|file| admin.join(file).symlink_metadata().is_ok())
    {
        refuse(&format!(
            "an operation is already in progress in {} ({file}); the worker finishes it first",
            tree.display()
        ))
    }
    let dirty = changes(&tree, &env).unwrap_or_else(|reason| refuse(&reason));
    if !dirty.is_empty() {
        refuse(&format!(
            "uncommitted changes in {}:\n{dirty}",
            tree.display()
        ))
    }

    let work = agent_work(&main).unwrap_or_else(|| refuse("no state directory: set AGENT_WORK"));
    let pinned =
        Pinned::new(&common, &work).unwrap_or_else(|| refuse("could not set up the lead's store"));
    match merge(&pinned, &tree, &env, &trunk, branch, worker) {
        Ok((code, report)) => {
            println!("{report}");
            exit(code)
        }
        Err(reason) => refuse(&reason),
    }
}

/// Merge origin's trunk into the checked-out `branch`, and return the exit code with its report:
/// 0 for a branch that now holds the trunk, 1 for a conflict left in the worktree.
fn merge(
    pinned: &Pinned,
    tree: &Path,
    env: &GitEnv,
    trunk: &str,
    branch: &str,
    worker: &str,
) -> Result<(i32, String), String> {
    let tip = pinned
        .origin_tip(trunk)?
        .ok_or_else(|| format!("origin has no {trunk} branch"))?;
    let commit = format!("refs/heads/{branch}^{{commit}}");
    let head = read(tree, env, &["rev-parse", "--verify", &commit])?;
    if !pinned.fetch_local(&head) {
        return Err(format!(
            "could not copy commit {head} into the lead's store"
        ));
    }
    let at = format!("origin/{trunk} {}", sha7(&tip));
    if pinned.is_ancestor(&tip, &head) {
        return Ok((0, format!("{branch} already holds {at}")));
    }

    let diff = |filter: &str| {
        pinned
            .read(&[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                filter,
                &tip,
                &head,
            ])
            .ok_or("could not compare the branch with the trunk")
    };
    // The merge writes the worker's side of a file along with the trunk's. A worker can commit
    // a change to a .claude/ file its sandbox keeps it from writing: only one already on disk,
    // put there by someone who can, may go in. Any case, as macOS folds it.
    let uninstalled: Vec<String> = paths(&diff("--diff-filter=ADMT")?)
        .filter(|path| {
            let folded = path.to_ascii_lowercase();
            folded == ".claude" || folded.starts_with(".claude/")
        })
        .filter(|path| !installed(pinned, tree, env, &head, path))
        .map(str::to_owned)
        .collect();
    if !uninstalled.is_empty() {
        return Err(format!(
            "these files under .claude/ differ on disk from {branch}'s commit, so the merge could install what nobody read: {}",
            uninstalled.join(" ")
        ));
    }
    // The merge writes a file the branch lacks only when the trunk added or changed it: one the
    // branch alone deleted stays deleted.
    let bases = pinned
        .read(&["merge-base", "--all", &tip, &head])
        .ok_or("the branch and the trunk share no commit")?;
    let mut changed = String::new();
    for base in bases.lines() {
        changed += &pinned
            .read(&["diff", "--name-only", "-z", "--no-renames", base, &tip])
            .ok_or("could not compare the trunk with the merge base")?;
    }
    let changed: HashSet<&str> = paths(&changed).collect();
    let lacking = diff("--diff-filter=D")?;
    let written = paths(&lacking).filter(|path| changed.contains(path));
    let lost = overwritten(pinned, tree, &head, written);
    if !lost.is_empty() {
        return Err(format!(
            "the merge would overwrite files git does not track: {}",
            lost.join(" ")
        ));
    }

    if !pinned.deliver(&tip) {
        return Err(format!("could not copy {at} into the repository"));
    }
    let subject = format!("Merge origin/{trunk} into {branch}");
    let trailer = format!("Agent-Session: {worker}");
    // The checks above see no renames, so the merge must not either: one into .claude/ would
    // carry the branch's edit to a path they passed.
    let out = ran(tree_git(tree, env)
        .args(["merge", "--ff", "--no-edit", "--no-autostash", "--no-log"])
        .args(["--strategy=ort", "--strategy-option=no-renames"])
        .arg("--no-overwrite-ignore")
        .args(["-m", &subject, "-m", &trailer, &tip]));
    if out.status.success() {
        let new = read(tree, env, &["rev-parse", "HEAD"])?;
        return Ok((0, format!("merged {at} into {branch}: {new}")));
    }
    // Without it, git runs a status inside each nested repository, under that one's config.
    let conflicts = [
        "diff",
        "--ignore-submodules=dirty",
        "--name-only",
        "-z",
        "--diff-filter=U",
    ];
    let unmerged = read(tree, env, &conflicts)?;
    let unmerged: Vec<&str> = paths(&unmerged).collect();
    if unmerged.is_empty() {
        let mut reason = format!(
            "the merge failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr).trim_end()
        );
        if let Err(left) = roll_back(tree, env) {
            reason += &format!("\n{left}");
        }
        return Err(reason);
    }
    let mut report = format!("{at} into {branch} conflicts: {}", unmerged.join(" "));
    let guarded: Vec<&str> = unmerged
        .iter()
        .copied()
        .filter(|path| path.to_ascii_lowercase().starts_with(".claude/"))
        .collect();
    if !guarded.is_empty() {
        report += &format!(
            "\nunder .claude/, where the worker's sandbox may stop it: {}",
            guarded.join(" ")
        );
    }
    Ok((1, report))
}
