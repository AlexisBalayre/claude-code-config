use crate::common::{agent_work, append_inbox, git, main_pin, Config};
use crate::pinned;
use crate::push_gate::{plans_files, unlist_plan};
use crate::ready_check::{clean, gh_json};
use serde_json::Value;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::exit;

/// Append a `MERGED <pr> <branch> <sha>` line to the lead's inbox for each merged PR of a
/// worktree branch that the inbox does not hold yet, and drop that branch's line from each
/// approved-plans file of `plans`, where it lists `main`'s push URL.
// The inbox is the only record of what was reported. Only a line its newline ends counts, as in
// board: an append that stopped partway leaves a fragment, and the next one starts below it.
fn poll(
    main: &Path,
    work: &Path,
    plans: &[PathBuf],
    trunk: &str,
    prefix: &str,
) -> Result<(), String> {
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
    let mut new: Vec<(u64, &str, String)> = prs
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
            .then(|| {
                (
                    number,
                    branch,
                    clean(&format!("{key}{branch} {sha}")) + "\n",
                )
            })
        })
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    new.sort();
    // Before the append: a reported merge is not looked at again, so a drop that failed would
    // never be retried.
    let url = git(main, &["remote", "get-url", "--push", "origin"])
        .ok_or("origin has no push URL here")?;
    for (_, branch, _) in &new {
        crate::thread::drop_record(work, branch);
        for file in plans {
            unlist_plan(file, branch, &url)
                .map_err(|error| format!("{}: {error}", file.display()))?;
        }
    }
    let lines: String = new.into_iter().map(|(_, _, line)| line).collect();
    append_inbox(work, &lines).map_err(failed)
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
        main,
        &work,
        &plans_files(&config, &work),
        &or_default("GIT_TRUNK", "main"),
        &or_default("WORKTREE_BRANCH_PREFIX", "feature"),
    )
    .unwrap_or_else(|error| fail(error));
}
