//! What a refused push must carry before the lead's grant lets it through.

use crate::common::{project_dir, Config};
use crate::pinned::{self, Merge, Pinned};
use crate::ready_check::sha7;
use regex_lite::Regex;
use std::path::Path;

/// One row a commit: its id, then each `Agent-Session` value, tab-separated.
pub(crate) const TRAILER_FORMAT: &str =
    "--format=%H%x09%(trailers:key=Agent-Session,valueonly,separator=%x09)";

/// The short ids of the rows of a `TRAILER_FORMAT` log that none of whose `Agent-Session` values
/// is exactly `worker`.
pub(crate) fn unsigned<'a>(commits: &'a str, worker: &str) -> Vec<&'a str> {
    commits
        .lines()
        .filter(|line| !line.split('\t').skip(1).any(|session| session == worker))
        .map(|line| sha7(line.split('\t').next().unwrap_or(line)))
        .collect()
}

/// Check `head`, the commit a push of `branch` sends for `worker`: every new commit carries the
/// worker's `Agent-Session` trailer, it merges cleanly onto origin's trunk, and the merge changes
/// no frozen path. A check that cannot run fails.
pub fn check(
    work: &Path,
    worker: &str,
    remote: &str,
    branch: &str,
    head: &str,
) -> Result<(), String> {
    // As in `board`: git run from a worktree reads the `.git` file its worker can rewrite.
    let cwd = std::env::current_dir().unwrap_or_default();
    if cwd
        .components()
        .any(|part| part.as_os_str() == ".worktrees")
    {
        return Err("run it from the main checkout, not inside .worktrees/".to_owned());
    }
    let common = pinned::common_dir(&project_dir())?;
    let common = Path::new(&common);
    let main = common.parent().ok_or("the git directory has no checkout")?;
    let config = Config::load(main);
    let trunk = Some(config.get("GIT_TRUNK"))
        .filter(|trunk| !trunk.is_empty())
        .unwrap_or_else(|| "main".into());
    let pinned = Pinned::new(common, work).ok_or("could not set up the lead's store")?;
    let trunk_tip = pinned
        .origin_tip(&trunk)?
        .ok_or_else(|| format!("origin has no {trunk} branch"))?;
    // From the repository alone, since a push sends what is not on origin yet.
    if !pinned.fetch_local(head) {
        return Err(format!(
            "could not copy commit {head} into the lead's store"
        ));
    }

    // Another remote's branch says nothing about what is new, so all above the trunk counts.
    let pushed = match remote {
        "origin" => pinned.origin_tip(branch)?,
        _ => None,
    };
    let mut log = vec![
        "log",
        "--no-show-signature",
        TRAILER_FORMAT,
        head,
        "--not",
        &trunk_tip,
    ];
    log.extend(pushed.as_deref());
    let commits = pinned.read(&log).ok_or("could not list the new commits")?;
    let unsigned = unsigned(&commits, worker);
    if !unsigned.is_empty() {
        return Err(format!(
            "no 'Agent-Session: {worker}' trailer on {}",
            unsigned.join(" ")
        ));
    }

    let tree = match pinned.merge(&trunk_tip, head) {
        Merge::Clean(tree) => tree,
        Merge::Conflicts(_, paths) => {
            let paths = paths.join(" ");
            return Err(format!("it conflicts with origin/{trunk} on {paths}"));
        }
        Merge::Failed => return Err(format!("the merge onto origin/{trunk} could not run")),
    };

    let frozen = config.get("FROZEN_PATHS_REGEX");
    if frozen.is_empty() {
        return Ok(());
    }
    // Case-insensitive, as the frozen-paths hook matches.
    let frozen = Regex::new(&format!("(?i){frozen}"))
        .map_err(|_| "FROZEN_PATHS_REGEX is not a valid pattern")?;
    let changed = pinned
        .read(&[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-only",
            &trunk_tip,
            &tree,
        ])
        .ok_or("could not list the changed paths")?;
    let allow = std::env::var("AGENT_FROZEN_ALLOW")
        .ok()
        .filter(|file| !file.is_empty())
        .and_then(|file| std::fs::read_to_string(file).ok())
        .unwrap_or_default();
    let refused: Vec<&str> = changed
        .split('\0')
        .filter(|path| !path.is_empty() && frozen.is_match(path))
        .filter(|path| !allow.lines().any(|line| line == format!("{branch} {path}")))
        .collect();
    if !refused.is_empty() {
        return Err(format!(
            "it changes frozen paths with no AGENT_FROZEN_ALLOW line for {branch}: {}",
            refused.join(" ")
        ));
    }
    Ok(())
}
