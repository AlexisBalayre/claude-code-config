use crate::added_lines::git_loud;
use crate::common::{
    agent_work, anchor_here, git, git_command, main_pin, neutral_config, pin, pinned, worktree_pin,
    Config,
};
use crate::pinned::{self, Pinned};
use crate::worktree_create::valid_name;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

const USAGE: &str = "Usage: .claude/bin/claude-hooks worktree-remove <name>... | --merged";

struct Repo {
    main: PathBuf,
    prefix: String,
    trunk: String,
    /// AGENT_APPROVED_PLANS: the lead's approved-plans file, read by the push gate.
    plans: String,
    fetched: bool,
    merged_only: bool,
    pinned: Pinned,
}

fn git_run(args: &[&str]) -> bool {
    pinned::git()
        .args(args)
        .status()
        .is_ok_and(|status| status.success())
}

fn tip_of(branch: &str) -> String {
    git_loud(&["rev-parse", &format!("refs/heads/{branch}")]).unwrap_or_else(|code| exit(code))
}

fn delete_branch(branch: &str) {
    if !git_run(&["branch", "-D", branch]) {
        exit(1)
    }
}

fn remove_empty_dirs(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_empty_dirs(&entry.path());
        }
    }
    let _ = std::fs::remove_dir(dir);
}

impl Repo {
    // A squash merge leaves the tip off the trunk, so only GitHub knows it shipped.
    // Returns the merged PR head that holds the tip: the tip itself, or a descendant
    // when commits were added on GitHub (a suggestion, Update branch). gh's stderr
    // stays visible: a failed lookup (no auth, say) reads as unshipped, and only
    // gh's error says it failed.
    fn shipped(&self, branch: &str, tip: &str) -> Option<String> {
        let listed = Command::new("gh")
            .args(["pr", "list", "--head", branch, "--base", &self.trunk])
            .args([
                "--state",
                "merged",
                "--json",
                "headRefOid",
                "--jq",
                ".[].headRefOid",
            ])
            .stderr(Stdio::inherit())
            .envs(pinned())
            .output();
        let oids = match listed {
            Ok(out) => String::from_utf8_lossy(&out.stdout).into_owned(),
            Err(error) => {
                eprintln!("gh: {error}");
                return None;
            }
        };
        oids.split_whitespace()
            .find(|oid| {
                self.pinned.obtain(oid)
                    && self.pinned.fetch_local(tip)
                    && self.pinned.is_ancestor(tip, oid)
            })
            .map(str::to_owned)
    }

    // Drops a deleted branch's line from the approved-plans file, so a later branch of
    // that name needs a fresh approval.
    fn unlist_plan(&self, branch: &str) {
        if !Path::new(&self.plans).is_file() {
            eprintln!("Kept {branch}'s line in approved-plans: AGENT_APPROVED_PLANS names no file here (the lead removes it)");
            return;
        }
        // A line holds its checkout's push URL, and another repository may name its branches as
        // this one does: only this repo's line of the branch goes.
        let Ok(url) = git_loud(&["remote", "get-url", "--push", "origin"]) else {
            eprintln!("Kept {branch}'s line in approved-plans: origin has no push URL here");
            return;
        };
        let rewritten = std::fs::read_to_string(&self.plans).and_then(|text| {
            let kept: Vec<&str> = text
                .lines()
                .filter(|line| {
                    let mut fields = line.split_whitespace();
                    !(fields.next() == Some(branch) && fields.next() == Some(&url))
                })
                .collect();
            std::fs::write(
                &self.plans,
                format!("{}\n", kept.join("\n").trim_end_matches('\n')),
            )
        });
        if let Err(error) = rewritten {
            eprintln!("{}: {error}", self.plans);
            exit(1)
        }
    }

    // Deletes a branch once a merged PR shipped its tip, and origin's copy too while it
    // still sits at that PR's head; or once origin's copy holds every commit. Otherwise
    // keeps it.
    fn drop_branch(&self, branch: &str, tip: &str, merged_head: Option<&str>) {
        let remote_tip = self.pinned.origin_tip(branch).unwrap_or_else(|error| {
            eprintln!("{error}");
            None
        });
        if let Some(merged_head) = merged_head {
            delete_branch(branch);
            self.unlist_plan(branch);
            if remote_tip.as_deref() == Some(merged_head) {
                // The lease has origin refuse the delete if the branch moved since the fetch.
                let lease = format!("--force-with-lease=refs/heads/{branch}:{merged_head}");
                let head = format!("refs/heads/{branch}");
                if !git_run(&["push", "--quiet", &lease, "origin", "--delete", &head]) {
                    eprintln!("Kept origin/{branch}: delete refused (see git's error above)");
                }
            } else if remote_tip.is_some() {
                eprintln!("Kept origin/{branch}: it moved past the merged tip");
            }
        } else if remote_tip.is_some_and(|remote| {
            self.pinned.fetch_local(tip) && self.pinned.is_ancestor(tip, &remote)
        }) {
            delete_branch(branch);
            self.unlist_plan(branch);
        } else {
            eprintln!(
                "Kept branch {branch}: no merged PR shipped it, and it has commits no remote holds"
            );
        }
    }

    fn remove(&self, name: &str) {
        if !valid_name(name) {
            eprintln!("Skipped '{name}': invalid worktree name (letters, digits, . _ - only; no leading dash)");
            return;
        }
        let dir = format!(".worktrees/{name}");
        if !Path::new(&dir).is_dir() {
            eprintln!("Skipped {name}: no worktree at {dir}");
            return;
        }
        // A merged worker's open session recreates its .claude/.cc-writes/, a directory with
        // no `.git`.
        if Path::new(&dir).join(".git").symlink_metadata().is_err() {
            remove_empty_dirs(Path::new(&dir));
            if Path::new(&dir).is_dir() {
                eprintln!("Kept {dir}: not a registered worktree, and it holds files");
            } else {
                println!("Removed leftover {dir}: no worktree, no files");
            }
            return;
        }

        let env = match worktree_pin(&self.main, &self.main.join(&dir)) {
            Ok(env) => env,
            Err(reason) => {
                eprintln!("Kept {dir}: {reason}");
                return;
            }
        };
        let shown = git_command()
            .envs(env)
            .args(["branch", "--show-current"])
            .output();
        let Some(branch) = shown
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
        else {
            eprintln!("Skipped {name}: {dir} is not a working worktree");
            return;
        };
        if branch.is_empty() {
            eprintln!("Kept {dir}: detached HEAD, whose commits no branch may hold");
            return;
        }
        // Before the removal: .worktrees/ can also hold worktrees other tools own, on
        // branches of their own.
        if !branch.starts_with(&format!("{}/", self.prefix)) {
            eprintln!("Kept {dir}: {branch} is not a {}/ branch", self.prefix);
            return;
        }
        let tip = tip_of(&branch);
        let mut merged_head = self.fetched.then(|| self.shipped(&branch, &tip)).flatten();
        if self.merged_only && merged_head.is_none() {
            eprintln!("Kept {dir}: no PR merged into the trunk shipped its tip");
            return;
        }
        // No --force: git refuses a worktree with uncommitted or untracked files. Its status
        // finds the admin dir through the worktree's `.git` file again, so only the common dir
        // and the neutral config hold it.
        let removed = pinned::git()
            .envs(neutral_config())
            .args(["worktree", "remove", &dir])
            .status();
        if !removed.is_ok_and(|status| status.success()) {
            eprintln!("Kept {dir}");
            return;
        }
        println!("Removed {dir}");
        if !self.fetched {
            return;
        }

        // A commit made in the worktree since the check above is the branch's too.
        let now = tip_of(&branch);
        if now != tip {
            merged_head = None;
        }
        self.drop_branch(&branch, &now, merged_head.as_deref());
    }
}

pub fn run(args: &[String]) {
    // The main checkout, which holds .worktrees/ and outlives any of them: by path where it
    // can be, since from inside a worktree git would ask files the worktree's writer controls.
    let refuse = |reason: String| -> ! {
        eprintln!("claude-hooks worktree-remove: {reason}");
        exit(1)
    };
    let main = match anchor_here().unwrap_or_else(|reason| refuse(reason)) {
        Some((main, _)) => main,
        // A worktree kept outside .worktrees/ is the user's own.
        None => {
            let common = git_loud(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
                .unwrap_or_else(|code| exit(code));
            Path::new(&common).parent().unwrap_or(Path::new("/")).into()
        }
    };
    pin(main_pin(&main).unwrap_or_else(|reason| refuse(reason)));
    if std::env::set_current_dir(&main).is_err() {
        exit(1)
    }
    let config = Config::load(".");
    let or_default = |key: &str, default: &str| {
        Some(config.get(key))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| default.into())
    };

    let merged_only = args.first().is_some_and(|arg| arg == "--merged");
    if args.is_empty() || (merged_only && args.len() > 1) {
        eprintln!("{USAGE}");
        exit(1)
    }

    // A stale origin ref could vouch for commits the remote no longer has, so
    // without a fresh fetch every branch is kept.
    let fetched = git_run(&["fetch", "--prune", "--quiet", "origin"]);
    if !fetched {
        eprintln!("Fetch failed: keeping every branch");
        if merged_only {
            exit(1)
        }
    }
    let pinned = agent_work(".")
        .and_then(|work| Pinned::new(&main.join(".git"), &work))
        .unwrap_or_else(|| {
            eprintln!("could not set up the lead's store: set AGENT_WORK");
            exit(1)
        });
    let repo = Repo {
        pinned,
        main,
        prefix: or_default("WORKTREE_BRANCH_PREFIX", "feature"),
        trunk: or_default("GIT_TRUNK", "main"),
        plans: config.get("AGENT_APPROVED_PLANS"),
        fetched,
        merged_only,
    };

    let mut names = args.to_vec();
    if merged_only {
        names = std::fs::read_dir(".worktrees")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort();
    }
    for name in &names {
        repo.remove(name);
    }

    // Before the branch pass: an entry whose directory is gone still reports its
    // worktreepath, and git refuses to delete a branch such an entry holds.
    if !git_run(&["worktree", "prune"]) {
        exit(1)
    }

    // A branch whose worktree went by hand, or whose removal kept the branch, has
    // no worktree left to list it: --merged also drops those a merged PR shipped.
    if merged_only {
        let format = "--format=%(refname:short) %(worktreepath)";
        let heads = format!("refs/heads/{}/", repo.prefix);
        for line in git(".", &["for-each-ref", format, &heads])
            .unwrap_or_default()
            .lines()
        {
            let (branch, worktree) = line.split_once(' ').unwrap_or((line, ""));
            if !worktree.is_empty() {
                continue;
            }
            let tip = tip_of(branch);
            let Some(merged_head) = repo.shipped(branch, &tip) else {
                continue;
            };
            println!("Removing branch {branch}: no worktree, and a merged PR shipped it");
            repo.drop_branch(branch, &tip, Some(&merged_head));
        }
    }
}
