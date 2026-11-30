//! The lead's git on a repository its workers can write. Replace refs, grafts, the
//! commit-graph and the multi-pack-index are turned off, and `Pinned` also reads no shallow
//! file or `info/attributes` line. The shared object store itself is trusted: a pack or an
//! object file rewritten or added there, an `alternates` entry and a redirected object
//! directory go unnoticed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

/// git under this run's pin with replace refs, grafts, the commit-graph and the
/// multi-pack-index off, for a call that needs the repository's own refs or index.
pub fn git() -> Command {
    let mut command = crate::common::git_command();
    command
        .args(["--no-replace-objects", "-c", "core.commitGraph=false"])
        .args(["-c", "core.multiPackIndex=false"])
        // git takes the empty graft file below for one in use, and would advise against it.
        .args(["-c", "advice.graftFileDeprecated=false"])
        // The variables reach the git processes this one starts, too.
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_GRAFT_FILE", "/dev/null");
    command
}

#[derive(Debug)]
pub enum Merge {
    /// The id of the merged tree.
    Clean(String),
    /// The conflicting paths, space separated.
    Conflicts(String),
    Failed,
}

/// The common git directory of the repository `dir` is in, or why it cannot be used: git follows
/// a `commondir` file there to another repository, whose config, refs and objects stand in.
pub fn common_dir(dir: &str) -> Result<String, String> {
    let outside = "run it inside the repository";
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ];
    let paths = crate::common::git(dir, &args).ok_or(outside)?;
    let (own, common) = paths.split_once('\n').ok_or(outside)?;
    // Only a linked worktree's own git directory, under the common one, names another.
    let worktrees = Path::new(common).join("worktrees");
    let linked = Path::new(own).parent() == Some(worktrees.as_path());
    let moved = own != common && !linked;
    let file = Path::new(if moved { own } else { common }).join("commondir");
    if moved || file.exists() {
        return Err(format!(
            "{} points git at another repository: remove it",
            file.display()
        ));
    }
    Ok(common.to_owned())
}

/// `-c` options naming the remotes in `common`'s config and which of them are promisors, so a
/// read in a partial clone can fetch an object the clone lacks.
fn remote_options(common: &Path) -> Option<Vec<String>> {
    let out = Command::new("git")
        .env("GIT_DIR", common)
        .env("GIT_COMMON_DIR", common)
        .args(["config", "--file"])
        .arg(common.join("config"))
        .args(["--null", "--get-regexp", r"^remote\..*\.(url|promisor)$"])
        .output()
        .ok()?;
    let entries = String::from_utf8_lossy(&out.stdout);
    Some(
        entries
            .split_terminator('\0')
            .flat_map(|entry| ["-c".to_owned(), entry.replacen('\n', "=", 1)])
            .collect(),
    )
}

/// The repository's objects, read through an empty git directory of the lead's own, so none of
/// the repository's refs or `info/` files apply. An object git writes or fetches for a read, as
/// in a partial clone, stays in that directory. Removed on drop.
pub struct Pinned {
    main: PathBuf,
    common: PathBuf,
    scratch: PathBuf,
    remotes: Vec<String>,
}

impl Pinned {
    /// `common` is the main checkout's git directory. The scratch directory goes under `work`,
    /// the lead's state directory, since a worker can write the temporary directories.
    pub fn new(common: &Path, work: &Path) -> Option<Pinned> {
        // The time too: a pid is unique in one pid namespace only.
        let time = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        let name = format!("pinned.{}.{}", std::process::id(), time.as_nanos());
        let scratch = work.join(name);
        std::fs::create_dir_all(work).ok()?;
        std::fs::create_dir(&scratch).ok()?;
        let pinned = Pinned {
            main: common.parent()?.to_owned(),
            common: common.to_owned(),
            scratch,
            remotes: remote_options(common)?,
        };
        let made = Command::new("git")
            .args(["init", "--quiet", "--bare", "--template="])
            .arg(&pinned.scratch)
            .env_remove("GIT_DIR")
            .status()
            .ok()?;
        if !made.success() {
            return None;
        }
        // As an alternate, so no write lands in the store the workers share.
        let shared = format!("{}\n", common.join("objects").display());
        std::fs::write(pinned.scratch.join("objects/info/alternates"), shared).ok()?;
        Some(pinned)
    }

    fn command(&self, options: &[String], args: &[&str]) -> Command {
        let mut command = git();
        command
            // A lazy fetch would otherwise start maintenance, which can outlive the directory.
            .args(["-c", "maintenance.auto=false"])
            .args(options)
            .args(args)
            .env("GIT_DIR", &self.scratch)
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_SHALLOW_FILE")
            .stderr(Stdio::null());
        command
    }

    /// The stdout of a git read of the objects, without the trailing newline, or None when it
    /// fails. Refs do not exist here: name each commit by its id.
    pub fn read(&self, args: &[&str]) -> Option<String> {
        let out = self.command(&self.remotes, args).output().ok()?;
        out.status.success().then(|| {
            String::from_utf8_lossy(&out.stdout)
                .trim_end_matches('\n')
                .to_owned()
        })
    }

    /// Whether the repository holds the commit `id`. No remote is named, so a partial clone
    /// fetches nothing here: a lazy fetch of a commit brings its whole history.
    pub fn has_commit(&self, id: &str) -> bool {
        let commit = format!("{id}^{{commit}}");
        self.command(&[], &["cat-file", "-e", &commit])
            .status()
            .is_ok_and(|status| status.success())
    }

    pub fn is_ancestor(&self, commit: &str, of: &str) -> bool {
        self.read(&["merge-base", "--is-ancestor", commit, of])
            .is_some()
    }

    /// Merge `rev` into `trunk` in memory.
    pub fn merge(&self, trunk: &str, rev: &str) -> Merge {
        let args = ["merge-tree", "--write-tree", "--name-only", trunk, rev];
        let Ok(out) = self.command(&self.remotes, &args).output() else {
            return Merge::Failed;
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut lines = stdout.lines();
        // Exit 1 means a conflict only when the first line is the merged tree's id: git also
        // exits 1, with no id, on a rev it cannot merge.
        let tree = lines
            .next()
            .filter(|tree| tree.len() >= 40 && tree.bytes().all(|b| b.is_ascii_hexdigit()));
        match (out.status.code(), tree) {
            (Some(0), Some(tree)) => Merge::Clean(tree.to_owned()),
            (Some(1), Some(_)) => {
                let paths: Vec<&str> = lines.take_while(|line| !line.is_empty()).collect();
                Merge::Conflicts(paths.join(" "))
            }
            _ => Merge::Failed,
        }
    }

    /// The commit `origin` has on `branch`, as `ls-remote` reads it (a worker can rewrite the
    /// tracking ref), fetched when its object is missing. None when origin has no such branch.
    pub fn origin_tip(&self, branch: &str) -> Result<Option<String>, String> {
        // Checked at each call: the extension can be turned on after a worker launched, and
        // git then reads `config.worktree`, whose ssh command or upload-pack it would run.
        crate::common::refuse_worktree_config(&self.common)?;
        let head = format!("refs/heads/{branch}");
        let run = |args: &[&str]| {
            git()
                .arg("-C")
                .arg(&self.main)
                .args(args)
                // Named outright, so a `commondir` planted since `common_dir` ran is not read.
                .env("GIT_DIR", &self.common)
                .env("GIT_COMMON_DIR", &self.common)
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|out| out.status.success())
        };
        let listed = run(&["ls-remote", "origin", &head])
            .ok_or_else(|| format!("ls-remote origin {branch} failed"))?;
        // The pattern matches by suffix, so only the exact name counts.
        let Some(tip) = String::from_utf8_lossy(&listed.stdout)
            .lines()
            .find_map(|line| Some(line.split_once('\t').filter(|(_, name)| *name == head)?.0))
            .map(str::to_owned)
        else {
            return Ok(None);
        };
        if !self.has_commit(&tip) {
            // For the objects alone: FETCH_HEAD, a ref or its reflog would be written through
            // a symlink a worker put there, into any file the lead can write.
            let _ = run(&[
                "fetch",
                "--quiet",
                "--no-write-fetch-head",
                "--refmap=",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-auto-maintenance",
                "origin",
                &head,
            ]);
            if !self.has_commit(&tip) {
                return Err(format!("fetch origin {branch} failed"));
            }
        }
        Ok(Some(tip))
    }
}

impl Drop for Pinned {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

#[cfg(test)]
mod tests {
    use super::Pinned;

    // A pid is unique in one pid namespace only, and every lead run shares the state directory.
    #[test]
    fn two_live_runs_keep_their_own_scratch_directory() {
        let work = std::env::temp_dir().join(format!("pinned-test.{}", std::process::id()));
        let common = work.join("repo/.git");
        let first = Pinned::new(&common, &work).expect("a first scratch directory");
        drop(Pinned::new(&common, &work).expect("a second scratch directory"));
        assert!(first.scratch.is_dir());
        drop(first);
        let _ = std::fs::remove_dir_all(&work);
    }
}
