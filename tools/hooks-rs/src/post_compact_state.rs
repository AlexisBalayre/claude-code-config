use crate::app_token::{app_id, token, RENEWER, USE_WITHIN};
use crate::common::{agent_work, git, in_worker, project_dir, Config};
use crate::session::cwd;
use std::path::Path;
use std::process::{Command, Stdio};

const PR_LINE: &str = r#".[] | "    #\(.number) \(.headRefName | gsub("[^A-Za-z0-9._/-]"; "?") | .[:60]) @\(.headRefOid[:7]) review: \(("?pr=\(.number)" as $own | [.statusCheckRollup[] | select(.context == "claude-review" and ((.targetUrl // "") | endswith($own))) | .state][0]) // "none")""#;

// Paths and branch names are chosen by whoever made the worktree and land in Claude's
// context: keeping them to path-safe bytes stops one faking a line or a tag of this output.
fn safe(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'.'
            | b'_'
            | b'/'
            | b'('
            | b')'
            | b' '
            | b'-' => byte as char,
            _ => '?',
        })
        .collect()
}

pub fn run() {
    let cwd = cwd();
    // No git status, in any tree: refreshing the index runs the fsmonitor and clean filters
    // config names, and another session can point a worktree's .git file, or the shared
    // .git/config, at its own commands. The calls below only read refs and worktrees.
    if std::env::set_current_dir(project_dir()).is_err() {
        return;
    }
    let Some(top) = git(".", &["rev-parse", "--show-toplevel"]) else {
        return;
    };
    let branch = git(".", &["branch", "--show-current"])
        .filter(|branch| !branch.is_empty())
        .unwrap_or_else(|| "a detached HEAD".into());

    println!("Live state after compaction (read now; trust it over the summary):");
    if !cwd.is_empty() {
        println!("- session cwd: {}", safe(&cwd));
    }
    println!("- checkout: {} on {}", safe(&top), safe(&branch));

    println!("- other worktrees (path, branch):");
    let mut path = "";
    let worktrees = git(".", &["worktree", "list", "--porcelain"]).unwrap_or_default();
    for line in worktrees.split('\n') {
        let branch = if let Some(worktree) = line.strip_prefix("worktree ") {
            path = worktree;
            continue;
        } else if line.starts_with("branch ") {
            line.get("branch refs/heads/".len()..).unwrap_or("")
        } else if line.starts_with("detached") {
            "(detached)"
        } else {
            continue;
        };
        if path != top {
            println!("    {}  {}", safe(path), safe(branch));
        }
    }

    // The claude-review commit status sits on the PR's head commit, so "none" means the CI
    // review has not covered the current head. Only this user's PRs, and the bot's with a
    // GitHub App: on a busy repository, others' would crowd the session's own out of the 20.
    let Some(mut lines) = open_prs(None) else {
        println!("- open PRs: not read, `gh pr list` failed");
        return;
    };
    // A worker's `gh` is the bot already.
    let app = Config::main_checkout(Path::new("."))
        .filter(|main| !in_worker() && app_id(&Config::load(main)).is_some());
    if let Some(main) = app {
        let bots = agent_work(main)
            .and_then(|work| token(&work, USE_WITHIN))
            .and_then(|token| open_prs(Some(&token)));
        match bots {
            Some(bots) => lines.extend(bots),
            None => println!("- the bot's open PRs: not read; {RENEWER}"),
        }
    }
    if !lines.is_empty() {
        println!("- open PRs:\n{}", lines.join("\n"));
    }
}

/// A line for each open PR of the login `gh` runs as, or of the bot's `token`; None when the
/// list is not read. With no `gh`, there is nothing to report.
fn open_prs(token: Option<&str>) -> Option<Vec<String>> {
    let mut command = Command::new("gh");
    command
        .args([
            "pr", "list", "--author", "@me", "--state", "open", "--limit", "20",
        ])
        .args([
            "--json",
            "number,headRefName,headRefOid,statusCheckRollup",
            "--jq",
            PR_LINE,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    if let Some(token) = token {
        command.env("GH_TOKEN", token);
    }
    let Ok(prs) = command.output() else {
        return Some(Vec::new());
    };
    prs.status.success().then(|| {
        let lines = String::from_utf8_lossy(&prs.stdout);
        lines.lines().map(str::to_owned).collect()
    })
}
