//! The merge of origin's trunk into a worker's branch, made in the lead's store for a merge the
//! worker's sandbox stops. It writes nothing into the worker's tree or git directory: the worker
//! takes the commit with the command printed here.

use crate::common::{agent_work, anchor_here, main_pin, pin, worktree_pin, Config, GitEnv};
use crate::pinned::{self, Merge, Pinned};
use crate::ready_check::sha7;
use crate::worker_launch::{belongs_to, HIDDEN_NAMES};
use crate::worker_permission::issue_of;
use regex_lite::Regex;
use std::collections::BTreeSet;
use std::fs::Metadata;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::sync::OnceLock;

const USAGE: &str =
    "usage: claude-hooks worker-merge <handle>-<N> [--resolved <dir> | --install-left]";

/// The repository's settings that name a commit's author and sign it.
const COMMIT_KEYS: &str = r"^(user\..*|gpg\..*|commit\.gpgsign)$";

fn refuse(message: &str) -> ! {
    eprintln!("worker-merge: {message}");
    exit(2)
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

/// The stdout of a git call that reads the worktree's refs.
pub(crate) fn read(tree: &Path, env: &GitEnv, args: &[&str]) -> Result<String, String> {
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

/// A symbolic link, or a file with a second name: a write through either lands elsewhere too.
pub(crate) fn is_link(found: &Metadata) -> bool {
    found.is_symlink() || (found.is_file() && found.nlink() > 1)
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

/// Make `path` as a new directory: it follows no link and refuses a path that exists.
pub(crate) fn fresh_dir(path: &Path) -> Result<(), String> {
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|error| format!("{}: {error}", path.display()))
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
    // A directory of the store, which no worker writes: create_dir follows no link and fails on
    // a path that exists.
    let slot = pinned
        .store()
        .join(format!("merge-index.{}", std::process::id()));
    fresh_dir(&slot)?;
    let index = slot.join("index");
    let store = |args: &[&str]| output(pinned.command().env("GIT_INDEX_FILE", &index).args(args));
    let replaced = || -> Result<String, String> {
        store(&["read-tree", tree])?;
        for file in &files {
            let path = dir.join(file);
            let source = path.display().to_string();
            let blob = store(&["hash-object", "-w", "--no-filters", &source])?;
            let found = path.metadata().map_err(|error| error.to_string())?;
            let merged = store(&["--literal-pathspecs", "ls-tree", tree, "--", file])?;
            let kind = merged.split(' ').next().unwrap_or_default();
            if !["", "100644", "100755"].contains(&kind) {
                return Err(format!(
                    "{file} is no plain file in the merge, so no copy resolves it: take it to the \
                     user"
                ));
            }
            // A draft a file tool wrote lost the execute bit of the file it resolves.
            let runs = kind == "100755" || found.permissions().mode() & 0o100 != 0;
            let mode = if runs { "100755" } else { "100644" };
            let entry = format!("{mode},{blob},{file}");
            store(&["update-index", "--add", "--cacheinfo", &entry])?;
        }
        store(&["write-tree"])
    };
    let tree = replaced();
    let _ = std::fs::remove_dir_all(&slot);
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

/// The paths a worker's sandbox hides, as one regular expression over a whole path: a pattern
/// without `**/` names the worktree's first component, one with it any component, and the
/// path below a hidden directory is hidden too.
pub(crate) fn hidden_pattern() -> String {
    let names: Vec<String> = HIDDEN_NAMES
        .iter()
        .map(|name| {
            let (any, name) = match name.strip_prefix("**/") {
                Some(rest) => ("(^|/)", rest),
                None => ("^", *name),
            };
            let name = name.replace('.', r"\.").replace('*', "[^/]*");
            format!("{any}{name}(/|$)")
        })
        .collect();
    format!("({})", names.join("|"))
}

/// Whether the command updates the index alone for `path`, and the lead installs it: the harness
/// reads `.claude/` as its own, and a worker's sandbox hides a path from `HIDDEN_NAMES`. Both
/// fold case, as macOS does.
fn left_to_the_lead(path: &str) -> bool {
    static LEAD: OnceLock<Regex> = OnceLock::new();
    LEAD.get_or_init(|| {
        Regex::new(&format!(r"(?i)^\.claude(/|$)|{}", hidden_pattern())).expect("a pattern")
    })
    .is_match(path)
}

/// What the take command runs on each untracked path under an added one left to the lead, as `$1`
/// under the worktree `$0`: it prints the path unless it is a character device and no link. A Linux
/// sandbox binds `/dev/null` over each denied path, so ls-files lists a stub there, whether the
/// path is missing or a real file hides behind it. The script cannot tell the two apart: `run()`
/// refuses an added path left to the lead that already exists in the worktree, as it sees the
/// real one.
const STUB: &str = r#"[ -c "$0/$1" ] && [ ! -L "$0/$1" ] || printf "%s\n" "$1""#;

/// What the take command runs on each changed path that is not left to the lead, as `$1` under
/// the worktree `$0`, for a path the branch changes or deletes: it names the path when the
/// worker cannot read it. The project's own denies are the list the lead leaves alone; a deny
/// from another settings layer hides a name the list lacks, and the checks below would stop on it
/// without a word. A path deleted in the worktree reads the same. Only a regular file passes: a
/// Linux sandbox binds a character device over a denied path, which opens, and a FIFO would block.
/// The open is `true <`, not `: <`: a failed redirection on a special built-in ends the shell.
const PROBE_CHANGED: &str = r#"[ -L "$0/$1" ] || [ -d "$0/$1" ] || { [ -f "$0/$1" ] && true < "$0/$1"; } 2>/dev/null || printf "%s: the worker cannot read it: a Read deny worker-merge does not know hides it, it is deleted in the worktree, or a file mode or a special file blocks the open\n" "$1""#;

/// The same for a path the branch adds: it names the path when a folder above it exists and the
/// worker can neither list nor enter it, as a file left from before the branch moved could hide
/// there, or when the path itself is a character device and no link, the stub a Linux sandbox
/// binds over a denied path. A path the sandbox hides from a stat looks like a missing one: that
/// is not seen.
const PROBE_ADDED: &str = r#"if [ -c "$0/$1" ] && [ ! -L "$0/$1" ]; then printf "%s: the worker cannot read it: a Read deny worker-merge does not know hides it\n" "$1"; fi; d="$0/$1"; while d="${d%/*}"; [ "$d" != "$0" ]; do if [ -d "$d" ] && { [ ! -r "$d" ] || [ ! -x "$d" ]; }; then printf "%s: a folder above it is hidden from the worker by a Read deny worker-merge does not know\n" "$1"; break; fi; done"#;

/// Every git call of the take command, as `worker-merge` pins its own: `-c` outranks the config
/// a worker can write for these two keys only. The user's global and system config stay in
/// force, since a filter or `core.autocrlf` there decides what `restore` writes.
const PINNED_GIT: &str = "git -c core.fsmonitor= -c core.hooksPath=/dev/null";

/// What the worker runs in its worktree to move its branch from `head` to `id`. It stops, before
/// the branch moves, on a link git would write through, on a branch that moved since, on a staged
/// change, on an unstaged change to a file the commit changes and on an untracked file in the way
/// of one it adds. Under `.claude/`, and for a path the sandbox hides, it updates the index
/// alone: the lead installs those files. No step enters a nested repository, whose config names
/// commands. No command substitution: a worker's permission rules would send the call to the
/// lead.
/// Only the changed paths are read and written: a sandbox hides some files from reads.
/// `written` holds the directories git writes under: the worktree's admin dir, the reflogs and
/// the refs.
fn take(
    store: &Path,
    tree: &Path,
    written: [&Path; 3],
    changed: &[&str],
    added: &[&str],
    [head, id]: [&str; 2],
) -> String {
    let single = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let quoted = |path: &Path| single(&path.display().to_string());
    let (store, worktree) = (quoted(store), quoted(tree));
    let written = written.map(quoted).join(" ");
    let diff = format!("{PINNED_GIT} diff-tree -r -z --name-only {head} {id}");
    let adds = format!("{PINNED_GIT} diff-tree -r -z --name-only --diff-filter=A {head} {id}");
    let pattern = hidden_pattern();
    let hidden = single(&pattern);
    let lead = single(&format!(r"^\.claude(/|$)|{pattern}"));
    let stub = single(STUB);
    let (probe_changed, probe_added) = (single(PROBE_CHANGED), single(PROBE_ADDED));
    // The worker cannot read a hidden path, and a stat of one that exists in its tree fails: the
    // checks below leave it out. `read-tree -i` ignores the worktree, which would also let
    // through a changed file the worker cannot read that is not hidden: `ls-files --modified`
    // lists it, and grep -q stops the command without naming it. For an added path, ls-files looks for
    // any file git does not track, ignored ones included.
    // The command opens with `true`, not `!`: a worker takes a leading `!` for the prompt prefix
    // and strips it, which makes the call differ from the stored one.
    let mut command = format!(
        "true && ! {{ find {written} \\( -type l -o -type f -links +1 \\) \
         || echo 'find failed'; }} | grep . \
         && {PINNED_GIT} update-ref HEAD {head} {head} \
         && {PINNED_GIT} diff --quiet --cached {head} \
         && {PINNED_GIT} fetch --quiet --no-recurse-submodules --no-write-fetch-head \
         --no-auto-maintenance {store} refs/lead/{id} \
         && ! {diff} --diff-filter=a | grep -zivE {lead} | xargs -0r -n1 sh -c {probe_changed} \
         {worktree} | grep . \
         && ! {adds} | grep -zivE {lead} | xargs -0r -n1 sh -c {probe_added} {worktree} | grep . \
         && {diff} | grep -zivE {hidden} | xargs -0r {PINNED_GIT} -C {worktree} --literal-pathspecs \
         diff --quiet --ignore-submodules=dirty -- \
         && ! {diff} | grep -zivE {hidden} | xargs -0r {PINNED_GIT} -C {worktree} \
         --literal-pathspecs ls-files -z --modified -- | grep -zq . \
         && {PINNED_GIT} read-tree --no-recurse-submodules --dry-run -i -m {head} {id} \
         && ! {adds} | grep -zivE {lead} | xargs -0r {PINNED_GIT} -C {worktree} \
         --literal-pathspecs ls-files -z --others -- | grep -zq . \
         && ! {adds} | grep -ziE {lead} | xargs -0r {PINNED_GIT} -C {worktree} \
         --literal-pathspecs ls-files -z --others -- | xargs -0r -n1 sh -c {stub} {worktree} \
         | grep ."
    );
    // `restore` deletes a file or a link where it needs a directory, an ignored one too, and
    // writes into a nested repository, whose files ls-files does not list. A leading path the
    // commit itself changes is a file it removes, which the diff above covers.
    let leading: BTreeSet<&Path> = added
        .iter()
        .flat_map(|path| Path::new(path).ancestors().skip(1))
        .filter(|path| {
            let changed = |name| changed.contains(&name);
            !path.as_os_str().is_empty() && !path.to_str().is_some_and(changed)
        })
        .collect();
    for path in leading {
        let path = quoted(&tree.join(path));
        command.push_str(&format!(
            " && test ! -L {path} && test ! -e {path}/.git \
             && {{ test -d {path} || test ! -e {path}; }}"
        ));
    }
    command.push_str(&format!(" && {PINNED_GIT} reset --quiet --soft {id}"));
    // The paths start at the worktree's root, wherever the worker runs the command. `restore`
    // takes no empty list, and the index goes first: the worktree's step can fail on a file.
    let left = changed.iter().filter(|path| left_to_the_lead(path)).count();
    for (needed, filter, to) in [
        (left > 0, "-ziE", "--staged"),
        (left < changed.len(), "-zivE", "--staged --worktree"),
    ] {
        if needed {
            command.push_str(&format!(
                " && {diff} | grep {filter} {lead} | {PINNED_GIT} -C {worktree} --literal-pathspecs \
                 restore --no-recurse-submodules \
                 --source=HEAD {to} --pathspec-from-file=- --pathspec-file-nul"
            ));
        }
    }
    command
}

pub fn run(args: &[String]) {
    if std::env::var_os("AGENT_WORKER").is_some_and(|worker| !worker.is_empty()) {
        refuse("run it as the lead, not in a worker session")
    }
    if let [worker, flag] = args {
        if flag == "--install-left" {
            return crate::install_left::run(worker);
        }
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
    let tree = worktree_of(&main, &key).unwrap_or_else(|reason| refuse(&reason));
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
    let tip = format!("{reference}^{{commit}}");
    let head = read(&tree, &env, &["rev-parse", "--verify", &tip])
        .unwrap_or_else(|reason| refuse(&reason));

    let work = agent_work(&main)
        .and_then(|work| std::path::absolute(work).ok())
        .unwrap_or_else(|| refuse("no state directory: set AGENT_WORK"));
    let common = main.join(".git");
    let admin = env
        .iter()
        .find(|(key, _)| key == "GIT_DIR")
        .map(|(_, dir)| PathBuf::from(dir))
        .unwrap_or_else(|| refuse("the worktree has no git directory"));
    let pinned =
        Pinned::new(&common, &work).unwrap_or_else(|| refuse("could not set up the lead's store"));
    let written = [admin.as_path(), &common.join("logs"), &common.join("refs")];
    // Origin's trunk into the branch's head: the exit code with its report, 0 for a commit the
    // worker can take or a branch that holds the trunk, 1 for a conflict.
    let left = work.join(format!("merge-left.{worker}"));
    let merge = || -> Result<(i32, String), String> {
        // A run that makes no merge leaves no record of an earlier one to install.
        let _ = std::fs::remove_file(&left);
        let head = head.as_str();
        let tip = pinned
            .origin_tip(&trunk)?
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
        let nothing = || match resolved {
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
                    let record = work.join(format!("merge-conflict.{worker}"));
                    let sides = format!("{head} {tip}\n");
                    let Some(dir) = resolved else {
                        std::fs::write(&record, sides)
                            .map_err(|error| format!("{}: {error}", record.display()))?;
                        let paths = paths.join(" ");
                        return Ok((1, format!("{at} into {branch} conflicts: {paths}")));
                    };
                    let resolved = resolve(&pinned, &work, dir, &merged, &paths)?;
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
            let trailer = format!("Agent-Session: {worker}");
            commit(&pinned, &main, &merged, [head, &tip], [&subject, &trailer])
                .map_err(|reason| format!("could not commit the merge: {reason}"))?
        };
        let names = |filter: &[&str]| {
            let list = ["diff-tree", "-r", "-z", "--name-only"];
            pinned
                .read(&[&list[..], filter, &[head, &id]].concat())
                .ok_or("could not list what the commit changes")
        };
        let (changed, added) = (names(&[])?, names(&["--diff-filter=A"])?);
        let paths = |listing| str::split(listing, '\0').filter(|path| !path.is_empty());
        let changed: Vec<&str> = paths(&changed).collect();
        let added: Vec<&str> = paths(&added).collect();
        // The command and the report carry names on one line, and a lossy one names nothing.
        let unfit = |c: char| c.is_control() || c == char::REPLACEMENT_CHARACTER;
        if let Some(path) = changed.iter().find(|path| path.contains(unfit)) {
            return Err(format!(
                "the commit changes a path the command cannot carry: {path:?}"
            ));
        }
        // The restore of a visible path takes a literal pathspec, which covers a folder whole. A
        // file the commit turns into a folder with a path left to the lead below it would write
        // that path into the worktree.
        for path in changed.iter().filter(|path| left_to_the_lead(path)) {
            if let Some(above) = Path::new(path)
                .ancestors()
                .skip(1)
                .filter_map(Path::to_str)
                .find(|above| changed.contains(above) && !left_to_the_lead(above))
            {
                return Err(format!(
                    "the commit turns {above} into a folder that holds {path}, a path the \
                     worker's sandbox leaves to you: install the merge by hand"
                ));
            }
        }
        // The command skips a stub, so it cannot see an untracked file that the sandbox hides: it
        // is here, outside the sandbox, that one in the way of a path left to the lead stops.
        // macOS folds case: a path that differs from a tracked one in case only is that file,
        // so the tracked names are compared folded.
        let tracked = pinned
            .read(&["ls-tree", "-r", "-z", "--name-only", head])
            .unwrap_or_default()
            .to_lowercase();
        let is_tracked = |above: &str| {
            let above = above.to_lowercase();
            paths(&tracked).any(|name| {
                name == above
                    || name
                        .strip_prefix(&above)
                        .is_some_and(|l| l.starts_with('/'))
            })
        };
        for &path in &added {
            // A visible path stops only on itself: `read-tree -i` no longer finds, as macOS
            // folds case, an untracked `README.md` where the commit adds `readme.md`.
            let lead = left_to_the_lead(path);
            let in_the_way = Path::new(path)
                .ancestors()
                .filter_map(Path::to_str)
                .filter(|above| {
                    !above.is_empty() && (lead && left_to_the_lead(above) || *above == path)
                })
                .find(|above| {
                    // A sandbox that binds over a missing denied path leaves an empty file: it
                    // holds nothing, and the lead installs over it.
                    let left_behind = tree
                        .join(above)
                        .symlink_metadata()
                        .is_ok_and(|meta| meta.is_file() && meta.len() == 0);
                    tree.join(above).symlink_metadata().is_ok()
                        && !(lead && left_behind)
                        && !is_tracked(above)
                });
            if let Some(above) = in_the_way {
                let whose = if lead {
                    ", a path the worker's sandbox leaves to you: move it away or install the \
                     merge by hand"
                } else {
                    ": move it away"
                };
                return Err(format!(
                    "{above} is in the worktree and not in the branch, in the way of {path}{whose}"
                ));
            }
        }
        let mut report = format!("merged {at} into {branch}: {id}\n");
        let harness: Vec<&str> = changed
            .iter()
            .copied()
            .filter(|path| left_to_the_lead(path))
            .collect();
        if !harness.is_empty() {
            report += &format!(
                "The command leaves these in the worktree as they are, for you to install or \
                 delete from the store once you have read them: {}\n",
                harness.join(" ")
            );
            let record = format!("{id} {head}\n{}\n", harness.join("\n"));
            std::fs::write(&left, record)
                .map_err(|error| format!("{}: {error}", left.display()))?;
        }
        let command = take(
            pinned.store(),
            &tree,
            written,
            &changed,
            &added,
            [head, &id],
        );
        // The worker's permission hook allows this one command, read from the state directory,
        // which the worker's sandbox cannot write. A later run replaces it.
        let record = work.join(format!("merge-command.{worker}"));
        std::fs::write(&record, &command)
            .map_err(|error| format!("{}: {error}", record.display()))?;
        report +=
            &format!("The worker takes it from its worktree, with this one command:\n{command}");
        Ok((0, report))
    };
    match merge() {
        Ok((code, report)) => {
            // The whole report, the command the worker takes included, goes to a log: the lead
            // reads it from there when it sends that command.
            let log = work.join("logs").join(format!("worker-merge-{worker}.log"));
            // The merge is done by now: a log that cannot be written must not hide its result,
            // so the whole report goes to the screen instead.
            let logged = crate::common::ensure_dir(&work.join("logs"))
                .and_then(|()| crate::common::write_nofollow(&log, report.as_bytes()));
            if let Err(error) = logged {
                eprintln!("worker-merge: {}: {error}", log.display());
                println!("{}", report.trim_end());
                exit(code)
            }
            // The lead acts on a conflict's list and on the `.claude/` files to install, so they
            // stay on the screen; the command the worker takes does not.
            let shown = match code {
                0 => report
                    .split("The worker takes it")
                    .next()
                    .unwrap_or_default(),
                _ => &report,
            }
            .trim_end();
            println!("{shown}\nlog: {}", log.display());
            exit(code)
        }
        Err(reason) => refuse(&reason),
    }
}

#[cfg(test)]
mod tests {
    use super::fresh_dir;

    #[test]
    fn a_fresh_directory_is_refused_where_a_path_exists() {
        let base = std::env::temp_dir().join(format!("fresh-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir(&base).unwrap();
        let made = base.join("made");
        assert!(fresh_dir(&made).is_ok());
        assert!(fresh_dir(&made).is_err());
        let link = base.join("link");
        std::os::unix::fs::symlink(&base, &link).unwrap();
        assert!(fresh_dir(&link).is_err());
        let dangling = base.join("dangling");
        std::os::unix::fs::symlink(base.join("nowhere"), &dangling).unwrap();
        assert!(fresh_dir(&dangling).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
