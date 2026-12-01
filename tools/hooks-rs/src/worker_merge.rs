//! The merge of origin's trunk into a worker's branch, made in the lead's store for a merge the
//! worker's sandbox stops. It writes nothing into the worker's tree or git directory: the worker
//! takes the commit with the command printed here.

use crate::common::{agent_work, anchor_here, main_pin, pin, worktree_pin, Config, GitEnv};
use crate::pinned::{self, Merge, Pinned};
use crate::ready_check::sha7;
use crate::worker_launch::belongs_to;
use crate::worker_permission::issue_of;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

const USAGE: &str = "usage: claude-hooks worker-merge <handle>-<N> [--resolved <dir>]";

/// The repository's settings that name a commit's author and sign it.
const COMMIT_KEYS: &str = r"^(user\..*|gpg\..*|commit\.gpgsign)$";

fn refuse(message: &str) -> ! {
    eprintln!("worker-merge: {message}");
    exit(2)
}

fn worktree_of(main: &Path, key: &str) -> PathBuf {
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
        [tree] => tree.clone(),
        [] => refuse(&format!("no worktree for {key} under {}", holder.display())),
        _ => refuse(&format!(
            "several worktrees for {key} under {}",
            holder.display()
        )),
    }
}

/// The stdout of a git call that reads the worktree's refs.
fn read(tree: &Path, env: &GitEnv, args: &[&str]) -> Result<String, String> {
    let mut command = pinned::git();
    command.arg("-C").arg(tree);
    command.envs(env.iter().map(|(key, value)| (key, value)));
    output(command.args(args))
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

/// The files under `dir`, relative to `top`. A link would bring in a file nobody reviewed.
fn files_under(top: &Path, dir: &Path, found: &mut Vec<String>) -> Result<(), String> {
    let unreadable = |error: std::io::Error| format!("{}: {error}", dir.display());
    for entry in std::fs::read_dir(dir).map_err(unreadable)? {
        let entry = entry.map_err(unreadable)?;
        let (path, kind) = (entry.path(), entry.file_type().map_err(unreadable)?);
        if kind.is_dir() {
            files_under(top, &path, found)?;
            continue;
        }
        let name = path.strip_prefix(top).ok().and_then(Path::to_str);
        match name {
            Some(name) if kind.is_file() => found.push(name.to_owned()),
            _ => {
                return Err(format!(
                    "{} is a link or no plain file with a UTF-8 name",
                    path.display()
                ))
            }
        }
    }
    Ok(())
}

/// The merged `tree` with each of its `conflicts` replaced by the file the lead put under `dir`,
/// a directory of the state directory `work` that no worker writes.
fn resolve(
    pinned: &Pinned,
    work: &Path,
    dir: &str,
    tree: &str,
    conflicts: &[String],
) -> Result<String, String> {
    let real = |path: &Path| {
        path.canonicalize()
            .map_err(|error| format!("{}: {error}", path.display()))
    };
    let (dir, work) = (real(Path::new(dir))?, real(work)?);
    if dir == work || !dir.starts_with(&work) {
        return Err(format!(
            "--resolved takes a directory of the state directory {}",
            work.display()
        ));
    }
    let drafts = work.join("handoffs");
    if dir.starts_with(drafts.canonicalize().unwrap_or(drafts)) {
        return Err("--resolved takes a copy outside handoffs/, which a worker writes".into());
    }
    let mut files = Vec::new();
    files_under(&dir, &dir, &mut files)?;
    if let Some(extra) = files.iter().find(|file| !conflicts.contains(file)) {
        return Err(format!("{extra} is no conflict of this merge"));
    }
    if let Some(missing) = conflicts.iter().find(|path| !files.contains(path)) {
        return Err(format!("{} holds no file for {missing}", dir.display()));
    }
    let index = work.join(format!("merge-index.{}", std::process::id()));
    let store = |args: &[&str]| output(pinned.command().env("GIT_INDEX_FILE", &index).args(args));
    let replaced = || -> Result<String, String> {
        store(&["read-tree", tree])?;
        for file in &files {
            let path = dir.join(file);
            let source = path.display().to_string();
            let blob = store(&["hash-object", "-w", "--no-filters", &source])?;
            let found = path.metadata().map_err(|error| error.to_string())?;
            let merged = store(&["ls-tree", tree, "--", file])?;
            // A draft a file tool wrote lost the execute bit of the file it resolves.
            let runs = merged.starts_with("100755 ") || found.permissions().mode() & 0o100 != 0;
            let mode = if runs { "100755" } else { "100644" };
            let entry = format!("{mode},{blob},{file}");
            store(&["update-index", "--add", "--cacheinfo", &entry])?;
        }
        store(&["write-tree"])
    };
    let tree = replaced();
    let _ = std::fs::remove_file(&index);
    tree
}

/// Commit `tree` in the store as the merge of `tip` into `head`, signed where the repository
/// signs its commits, and keep it under `refs/lead/`.
fn commit(
    pinned: &Pinned,
    main: &Path,
    tree: &str,
    [head, tip]: [&str; 2],
    [subject, trailer]: [&str; 2],
) -> Result<String, String> {
    let settings = pinned.repo_options(COMMIT_KEYS);
    let signs = pinned
        .command()
        .args(&settings)
        .args(["config", "--type=bool", "--get", "commit.gpgsign"])
        .output()
        .is_ok_and(|out| out.stdout.starts_with(b"true"));
    let mut command = pinned.command();
    // A relative signing key starts where the repository's own commits run.
    command
        .arg("-C")
        .arg(main)
        .args(&settings)
        .arg("commit-tree");
    if signs {
        command.arg("-S");
    }
    command.args(["-p", head, "-p", tip, "-m", subject, "-m", trailer, tree]);
    let id = output(&mut command)?;
    output(
        pinned
            .command()
            .args(["update-ref", &format!("refs/lead/{id}"), &id]),
    )?;
    Ok(id)
}

/// What the worker runs in its worktree `tree` to move its branch from `head` to `id`. It stops
/// on a branch that moved since, and on uncommitted or untracked files that `restore` would
/// overwrite. A file the sandbox keeps from the worker stays as it was, modified and unstaged.
/// No command substitution: a worker's permission rules would send the call to the lead.
/// The user runs it too, outside the sandbox: no step enters a nested repository, whose config
/// names commands.
/// `restore` gets the `changed` paths alone: git cannot stat a file a sandbox hides from reads,
/// and would fail to create it again. It takes no empty list.
fn take(store: &Path, tree: &Path, head: &str, id: &str, changed: bool) -> String {
    let quoted = |path: &Path| path.display().to_string().replace('\'', r"'\''");
    let (store, tree) = (quoted(store), quoted(tree));
    // read-tree takes an ignored file for one it may overwrite, so ls-files looks for any file
    // git does not track where the commit adds one, and grep prints it and stops the command.
    let mut command = format!(
        "git update-ref HEAD {head} {head} \
         && git diff --quiet --cached {head} \
         && git diff --quiet --ignore-submodules=dirty \
         && git fetch --quiet --no-recurse-submodules '{store}' refs/lead/{id} \
         && git read-tree --dry-run -m -u {head} {id} \
         && ! git diff-tree -r -z --name-only --diff-filter=A {head} {id} \
         | xargs -0r git -C '{tree}' --literal-pathspecs ls-files --others -- \
         | grep . \
         && git reset --quiet --soft {id}"
    );
    if changed {
        // The paths start at the worktree's root, wherever the worker runs the command.
        command.push_str(&format!(
            " && git diff-tree -r -z --name-only {head} {id} \
             | git -C '{tree}' --literal-pathspecs restore --source=HEAD --staged --worktree \
             --pathspec-from-file=- --pathspec-file-nul"
        ));
    }
    command
}

pub fn run(args: &[String]) {
    if std::env::var_os("AGENT_WORKER").is_some_and(|worker| !worker.is_empty()) {
        refuse("run it as the lead, not in a worker session")
    }
    let (worker, resolved) = match args {
        [worker] => (worker, None),
        [worker, flag, dir] if flag == "--resolved" => (worker, Some(dir.as_str())),
        _ => {
            eprintln!("{USAGE}");
            exit(2)
        }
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
    let tree = worktree_of(&main, &key);
    let env = worktree_pin(&main, &tree).unwrap_or_else(|reason| refuse(&reason));

    // Any other branch, the trunk above all, is not this worker's to merge into.
    let reference = read(&tree, &env, &["symbolic-ref", "--quiet", "HEAD"]).unwrap_or_default();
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
    let commit = format!("{reference}^{{commit}}");
    let head = read(&tree, &env, &["rev-parse", "--verify", &commit])
        .unwrap_or_else(|reason| refuse(&reason));

    let work = agent_work(&main)
        .and_then(|work| std::path::absolute(work).ok())
        .unwrap_or_else(|| refuse("no state directory: set AGENT_WORK"));
    let pinned = Pinned::new(&main.join(".git"), &work)
        .unwrap_or_else(|| refuse("could not set up the lead's store"));
    let merge = Request {
        pinned: &pinned,
        main: &main,
        work: &work,
        tree: &tree,
        trunk: &trunk,
        branch,
        head: &head,
        worker,
        resolved,
    };
    match merge.run() {
        Ok((code, report)) => {
            println!("{report}");
            exit(code)
        }
        Err(reason) => refuse(&reason),
    }
}

struct Request<'a> {
    pinned: &'a Pinned,
    main: &'a Path,
    work: &'a Path,
    tree: &'a Path,
    trunk: &'a str,
    branch: &'a str,
    head: &'a str,
    worker: &'a str,
    resolved: Option<&'a str>,
}

impl Request<'_> {
    /// Merge origin's trunk into the branch's head, and return the exit code with its report:
    /// 0 for a commit the worker can take or a branch that holds the trunk, 1 for a conflict.
    fn run(&self) -> Result<(i32, String), String> {
        let Request {
            pinned,
            trunk,
            branch,
            head,
            ..
        } = *self;
        let tip = pinned
            .origin_tip(trunk)?
            .ok_or_else(|| format!("origin has no {trunk} branch"))?;
        if !pinned.fetch_local(head) {
            return Err(format!(
                "could not copy commit {head} into the lead's store"
            ));
        }
        let at = format!("origin/{trunk} {}", sha7(&tip));
        if pinned.is_ancestor(&tip, head) {
            return Ok((0, format!("{branch} already holds {at}")));
        }
        let nothing = || match self.resolved {
            Some(_) => Err("--resolved: this merge has no conflict".to_owned()),
            None => Ok(()),
        };
        let id = if pinned.is_ancestor(head, &tip) {
            nothing()?;
            tip
        } else {
            let merged = match pinned.merge_without_renames(head, &tip) {
                Merge::Clean(merged) => {
                    nothing()?;
                    merged
                }
                Merge::Conflicts(merged, paths) => {
                    // A copy reviewed against other commits would undo what moved since.
                    let record = self.work.join(format!("merge-conflict.{}", self.worker));
                    let sides = format!("{head} {tip}\n");
                    let Some(dir) = self.resolved else {
                        std::fs::write(&record, sides)
                            .map_err(|error| format!("{}: {error}", record.display()))?;
                        let paths = paths.join(" ");
                        return Ok((1, format!("{at} into {branch} conflicts: {paths}")));
                    };
                    let resolved = resolve(pinned, self.work, dir, &merged, &paths)?;
                    if std::fs::read_to_string(&record).ok().as_ref() != Some(&sides) {
                        return Err(format!(
                            "--resolved: no run without it reported the conflicts of {at} into \
                             {branch} at {}: run one, and review its conflicts",
                            sha7(head)
                        ));
                    }
                    resolved
                }
                Merge::Failed => return Err(format!("the merge of {at} could not run")),
            };
            let subject = format!("Merge origin/{trunk} into {branch}");
            let trailer = format!("Agent-Session: {}", self.worker);
            commit(
                pinned,
                self.main,
                &merged,
                [head, &tip],
                [&subject, &trailer],
            )
            .map_err(|reason| format!("could not commit the merge: {reason}"))?
        };
        let changed = pinned.read(&["diff", "--quiet", head, &id]).is_none();
        Ok((
            0,
            format!(
                "merged {at} into {branch}: {id}\n\
                 The worker takes it from its worktree, with this one command:\n{}",
                take(pinned.store(), self.tree, head, &id, changed)
            ),
        ))
    }
}
