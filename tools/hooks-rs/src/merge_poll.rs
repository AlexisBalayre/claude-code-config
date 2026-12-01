use crate::common::{agent_work, main_pin, Config};
use crate::pinned;
use crate::ready_check::{clean, gh_json};
use serde_json::Value;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::exit;

/// Append a `MERGED <pr> <branch> <sha>` line to the lead's inbox for each merged PR of a
/// worktree branch that the inbox does not hold yet.
// The inbox is the only record of what was reported. Only a line its newline ends counts, as in
// board: an append that stopped partway leaves a fragment, and the next one starts below it.
fn poll(work: &Path, trunk: &str, prefix: &str) -> Result<(), String> {
    // By update, so an old PR merged today is inside the limit: gh lists by creation.
    let prs = gh_json(&[
        "pr",
        "list",
        "--state",
        "merged",
        "--base",
        trunk,
        "--search",
        "sort:updated-desc",
        "--limit",
        "100",
        "--json",
        "number,headRefName,mergeCommit,state,isCrossRepository",
    ])?;
    let prs = prs.as_array().ok_or("gh pr list printed no list")?;
    let path = work.join("lead-inbox.txt");
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    let seen = match std::fs::read(&path) {
        Ok(text) => String::from_utf8_lossy(&text).into_owned(),
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(failed(error)),
    };
    let prefix = format!("{prefix}/");
    let mut new: Vec<(u64, String)> = prs
        .iter()
        .filter_map(|pr: &Value| {
            let number = pr["number"].as_u64()?;
            let branch = pr["headRefName"].as_str()?;
            let sha = pr["mergeCommit"]["oid"].as_str()?;
            // A fork can name its branch like a worktree's, and must start no cleanup here.
            let ours = pr["state"] == "MERGED"
                && pr["isCrossRepository"] == false
                && branch.starts_with(&prefix);
            // At the start of a line only: a GRANT? line quotes a worker's call.
            let key = format!("MERGED {number} ");
            (ours
                && !seen
                    .split_inclusive('\n')
                    .any(|line| line.ends_with('\n') && line.starts_with(&key)))
            .then(|| (number, clean(&format!("{key}{branch} {sha}")) + "\n"))
        })
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    new.sort();
    let start = if seen.is_empty() || seen.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let lines: String = std::iter::once(start.to_owned())
        .chain(new.into_iter().map(|(_, line)| line))
        .collect();
    std::fs::create_dir_all(work)
        .map_err(|error| format!("{}: {error}", work.display()))
        .and_then(|()| {
            std::fs::File::options()
                .append(true)
                .create(true)
                .open(&path)
                .and_then(|mut inbox| inbox.write_all(lines.as_bytes()))
                .map_err(failed)
        })
}

pub fn run(args: &[String]) {
    let fail = |message: String| -> ! {
        eprintln!("merge-poll: {message}");
        exit(2)
    };
    if !args.is_empty() {
        eprintln!("usage: claude-hooks merge-poll");
        exit(2)
    }
    // gh and git read the repository's config here, and a worker writes its worktree's.
    let cwd = std::env::current_dir().unwrap_or_default();
    if cwd
        .components()
        .any(|part| part.as_os_str() == ".worktrees")
    {
        fail("run it from the main checkout, not inside .worktrees/".to_owned());
    }
    let common = pinned::common_dir(".").unwrap_or_else(|reason| fail(reason));
    let main = Path::new(&common).parent().unwrap_or(Path::new("/"));
    // gh runs git to pick the repository: hold it to the main checkout's, on every run, since a
    // worker can turn the worktree config on after launch.
    for (key, value) in main_pin(main).unwrap_or_else(|reason| fail(reason)) {
        std::env::set_var(key, value);
    }
    let work =
        agent_work(main).unwrap_or_else(|| fail("no state directory: set AGENT_WORK".to_owned()));
    let config = Config::load(main);
    let or_default = |key: &str, default: &str| {
        Some(config.get(key))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| default.into())
    };
    poll(
        &work,
        &or_default("GIT_TRUNK", "main"),
        &or_default("WORKTREE_BRANCH_PREFIX", "feature"),
    )
    .unwrap_or_else(|error| fail(error));
}
