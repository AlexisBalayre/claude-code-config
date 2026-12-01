//! The main checkout's fast-forward to origin's trunk, with every object read from the lead's
//! store. Its files run as hooks, and a plain `git merge` would write them from the shared object
//! store, which workers write.

use crate::common::{agent_work, anchor_here, main_pin, pin, Config};
use crate::pinned::{self, Pinned};
use crate::ready_check::sha7;
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};
use std::process::{exit, Command, Stdio};

/// The repository's settings that decide what a checkout writes.
const CHECKOUT_KEYS: &str = r"^(core\.(autocrlf|eol|safecrlf|filemode|symlinks|ignorecase|precomposeunicode|attributesfile)|filter\..*)$";

const UNFINISHED: [&str; 5] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge",
    "rebase-apply",
];

/// Nothing of the repository runs from a call on it.
const QUIET: [&str; 4] = ["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor="];

fn refuse(message: &str) -> ! {
    eprintln!("trunk-update: {message}");
    exit(2)
}

/// git on the repository `common`, for its refs.
fn repository(common: &Path) -> Command {
    let mut command = pinned::git();
    command
        .args(QUIET)
        .env("GIT_DIR", common)
        .env("GIT_COMMON_DIR", common);
    command
}

/// The stdout of `command` without the trailing newline, or what it said when it failed.
fn output(command: &mut Command) -> Result<String, String> {
    let out = command
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim_end().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .trim_end_matches('\n')
        .to_owned())
}

/// Refuse a symbolic or hard link at `path` under `common`, or on the way to it: git appends to
/// a reflog in place, so a link there would have it write a file of a worker's choice.
fn refuse_links(common: &Path, path: &str) {
    let mut at = common.to_owned();
    for part in std::iter::once(None).chain(Path::new(path).components().map(Some)) {
        if let Some(Component::Normal(name)) = part {
            at.push(name);
        }
        let Ok(found) = at.symlink_metadata() else {
            continue;
        };
        if found.is_symlink() || (found.is_file() && found.nlink() > 1) {
            refuse(&format!(
                "{} is a link, which git would write through",
                at.display()
            ))
        }
    }
}

/// Of the paths `added` by the update, those where `main` holds something `old` does not track:
/// an ignored file, which git can overwrite without a word.
fn overwritten<'a>(
    pinned: &Pinned,
    main: &Path,
    old: &str,
    added: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let untracked = |path: &Path| {
        let name = path.to_string_lossy();
        pinned
            .read(&["--literal-pathspecs", "ls-tree", old, "--", &name])
            .is_none_or(|entry| entry.is_empty())
    };
    added
        .filter(|added| {
            Path::new(added)
                .ancestors()
                .enumerate()
                .filter(|(_, path)| !path.as_os_str().is_empty())
                .any(|(depth, path)| {
                    main.join(path)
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
    if !args.is_empty() {
        refuse("usage: claude-hooks trunk-update")
    }
    let main = match anchor_here().unwrap_or_else(|reason| refuse(&reason)) {
        Some((main, None)) => main,
        _ => refuse("run it from the main checkout, not inside .worktrees/"),
    };
    pin(main_pin(&main).unwrap_or_else(|reason| refuse(&reason)));
    let trunk = Some(Config::load(&main).get("GIT_TRUNK"))
        .filter(|trunk| !trunk.is_empty())
        .unwrap_or_else(|| "main".into());
    let common = main.join(".git");
    let reference = format!("refs/heads/{trunk}");
    for path in [&reference, &format!("logs/{reference}"), "logs/HEAD"] {
        refuse_links(&common, path)
    }
    let checked_out = output(repository(&common).args(["symbolic-ref", "--quiet", "HEAD"]));
    if checked_out.as_deref() != Ok(reference.as_str()) {
        refuse(&format!("{} is not on {trunk}", main.display()))
    }
    if let Some(file) = UNFINISHED
        .iter()
        .find(|file| common.join(file).symlink_metadata().is_ok())
    {
        refuse(&format!(
            "an operation is already in progress in {} ({file})",
            main.display()
        ))
    }
    let work = agent_work(&main)
        .and_then(|work| std::path::absolute(work).ok())
        .unwrap_or_else(|| refuse("no state directory: set AGENT_WORK"));
    let pinned =
        Pinned::new(&common, &work).unwrap_or_else(|| refuse("could not set up the lead's store"));
    // An index of the lead's own: a worker can write the repository's.
    let index = work.join(format!("trunk-index.{}", std::process::id()));
    let done = update(&pinned, &main, &trunk, &index);
    let _ = std::fs::remove_file(&index);
    match done {
        Ok(report) => println!("{report}"),
        Err(reason) => refuse(&reason),
    }
}

fn update(pinned: &Pinned, main: &Path, trunk: &str, index: &Path) -> Result<String, String> {
    let common = main.join(".git");
    let reference = format!("refs/heads/{trunk}");
    let new = pinned
        .origin_tip(trunk)?
        .ok_or_else(|| format!("origin has no {trunk} branch"))?;
    let old = output(repository(&common).args(["show-ref", "--verify", "--hash", &reference]))?;
    // The store holds all origin's trunk reaches, so it knows `old` only as part of that.
    if !pinned.is_ancestor(&old, &new) {
        return Err(format!(
            "{trunk} at {old} is no fast-forward to origin's {new}"
        ));
    }
    let settings = pinned.repo_options(CHECKOUT_KEYS);
    let files = |args: &[&str]| {
        output(
            pinned
                .command()
                .arg("-C")
                .arg(main)
                .args(&settings)
                .args(["-c", "core.bare=false", "-c", "submodule.recurse=false"])
                .env("GIT_WORK_TREE", main)
                .env("GIT_INDEX_FILE", index)
                .args(args),
        )
    };
    files(&["read-tree", &old])?;
    files(&["update-index", "-q", "--refresh"])?;
    let changed = files(&["diff-files", "--name-only", "--ignore-submodules=all"])?;
    if !changed.is_empty() {
        return Err(format!("local changes in {}:\n{changed}", main.display()));
    }
    if old == new {
        return Ok(format!("{trunk} is already at origin's {new}"));
    }
    let added = pinned
        .read(&[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=A",
            &old,
            &new,
        ])
        .ok_or("could not compare the trunk with origin's")?;
    let added = added.split('\0').filter(|path| !path.is_empty());
    let lost = overwritten(pinned, main, &old, added);
    if !lost.is_empty() {
        return Err(format!(
            "the update would overwrite files git does not track: {}",
            lost.join(" ")
        ));
    }
    // First, so that a copy that fails leaves the files as they were.
    if !pinned.deliver(&new) {
        return Err(format!("could not copy {new} into the repository"));
    }
    files(&["read-tree", "-m", "-u", &old, &new])?;
    let reason = format!("trunk-update: fast-forward to {}", sha7(&new));
    output(repository(&common).args(["update-ref", "-m", &reason, &reference, &new, &old]))?;
    replace_index(&common, index)
        .map_err(|error| format!("{trunk} is at {new}, but its index is stale: {error}"))?;
    Ok(format!("{trunk} is at {new}"))
}

/// Move a copy of `index` over the repository's index. A rename replaces a link a worker put
/// there, and the copy opens no file that already exists.
fn replace_index(common: &Path, index: &Path) -> std::io::Result<()> {
    let aside = common.join("index.trunk-update");
    let _ = std::fs::remove_file(&aside);
    std::io::copy(&mut File::open(index)?, &mut File::create_new(&aside)?)?;
    std::fs::rename(aside, common.join("index"))
}
