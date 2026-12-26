//! The lead's git on a repository its workers can write. A worker can write the shared object
//! store, and git does not rehash an object it walks to there, so `Pinned` reads a repository of
//! the lead's own.

use std::collections::BTreeMap;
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
    /// The id of the merged tree, which holds the conflict markers, and the conflicting paths.
    Conflicts(String, Vec<String>),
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

/// Settings of every call on the store: nothing prunes it or runs from it, and each object that
/// arrives is checked. No setting of the lead's own converts a file: a kept checkout is not
/// rewritten where a conversion changed, so it must not read one.
const STORE: [&str; 10] = [
    "core.autocrlf=false",
    "core.eol=lf",
    "core.safecrlf=false",
    "core.attributesFile=/dev/null",
    "gc.auto=0",
    "maintenance.auto=false",
    "fetch.fsckObjects=true",
    "transfer.fsckObjects=true",
    "core.hooksPath=/dev/null",
    "core.fsmonitor=",
];

/// The repository's settings that reading origin needs, to reach it and sign in.
const REMOTE_KEYS: &str = r"^(remote\.origin\.(url|proxy|proxyauthmethod|uploadpack|vcs)|core\.(sshcommand|gitproxy|askpass)|(ssh|http|credential|protocol)\..*|url\..*\.insteadof)$";

/// The files a package manager reads a package from.
const MANIFESTS: [&str; 15] = [
    "package.json",
    "package.json5",
    "package.yaml",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "Cargo.toml",
    "go.mod",
    "Gemfile",
    "*.gemspec",
    "composer.json",
    "deno.json",
    "deno.jsonc",
    "mix.exs",
    "pubspec.yaml",
];

/// Whether the file `path` names is one a package manager reads a package from.
pub(crate) fn is_manifest(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    MANIFESTS
        .iter()
        .any(|manifest| match manifest.strip_prefix('*') {
            Some(end) => name.ends_with(end),
            None => name == *manifest,
        })
}

/// Whether `tree` holds nothing, or an empty folder, at `path`, as git listed it.
fn blank(tree: &Path, path: &str) -> bool {
    // A name that is not UTF-8 reaches here altered, and its folder would pass for missing.
    if path.contains(char::REPLACEMENT_CHARACTER) {
        return false;
    }
    let at = tree.join(path);
    match at.symlink_metadata() {
        Ok(found) => {
            found.is_dir()
                && std::fs::read_dir(at).is_ok_and(|mut entries| entries.next().is_none())
        }
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// A bare repository of the lead's own, which no worker can write. Objects enter it by
/// `git fetch` alone, which names each by its content, and its `refs/lead/<id>` marks a commit
/// that arrived with all it reaches.
pub struct Pinned {
    main: PathBuf,
    common: PathBuf,
    store: PathBuf,
}

impl Pinned {
    /// `common` is the main checkout's git directory. The store goes under `work`, the lead's
    /// state directory.
    pub fn new(common: &Path, work: &Path) -> Option<Pinned> {
        // Absolute, since git runs in the main checkout, where a relative remote URL starts.
        let work = std::path::absolute(work).ok()?;
        let store = work.join("store.git");
        remove_leftover(&store);
        if !store.join("HEAD").is_file() {
            create(&work, &store)?;
        }
        Some(Pinned {
            main: common.parent()?.to_owned(),
            common: common.to_owned(),
            store,
        })
    }

    /// The main checkout.
    pub fn main(&self) -> &Path {
        &self.main
    }

    /// git on the store, with none of the repository's config.
    pub fn command(&self) -> Command {
        let mut command = git();
        for setting in STORE {
            command.args(["-c", setting]);
        }
        command
            .env("GIT_DIR", &self.store)
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_SHALLOW_FILE")
            .stderr(Stdio::null());
        command
    }

    /// The stdout of a git read of the store, without the trailing newline, or None when it
    /// fails. The repository's refs do not exist here: name each commit by its id.
    pub fn read(&self, args: &[&str]) -> Option<String> {
        let out = self.command().args(args).output().ok()?;
        out.status.success().then(|| {
            String::from_utf8_lossy(&out.stdout)
                .trim_end_matches('\n')
                .to_owned()
        })
    }

    /// Whether the store holds the commit `id` and all it reaches. A fetch that failed can
    /// leave objects behind, but no ref.
    fn holds(&self, id: &str) -> bool {
        let commit = format!("refs/lead/{id}^{{commit}}");
        self.read(&["cat-file", "-e", &commit]).is_some()
    }

    /// Copy the commit `id` into the store from the repository `source` names, and return
    /// whether the store then holds it.
    fn fetch(&self, options: &[String], source: &[&str], id: &str) -> bool {
        // An id goes into a refspec, where other text could name other refs.
        if id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        if self.holds(id) {
            return true;
        }
        // A second try: another run's fetch of `id` can hold the lock of its ref.
        (0..2).any(|_| {
            let _ = self
                .command()
                .arg("-C")
                .arg(&self.main)
                .args(options)
                .args(["fetch", "--quiet", "--no-write-fetch-head", "--no-tags"])
                .args(["--no-recurse-submodules", "--no-auto-maintenance"])
                .args(source)
                .arg(format!("+{id}:refs/lead/{id}"))
                .status();
            self.holds(id)
        })
    }

    /// Copy the commit `id` from the repository its workers write, as for a commit not pushed.
    pub fn fetch_local(&self, id: &str) -> bool {
        if crate::common::refuse_worktree_config(&self.common).is_err() {
            return false;
        }
        let common = self.common.display().to_string();
        // The sending side reads what a worker writes: what it leaves out fails the fetch.
        // GIT_COMMON_DIR keeps a planted `commondir` unread, and --strict keeps git from
        // entering a `.git` planted inside the git directory.
        let upload = format!(
            "--upload-pack=GIT_COMMON_DIR='{}' GIT_SHALLOW_FILE= GIT_GRAFT_FILE=/dev/null \
             git --no-replace-objects -c core.commitGraph=false -c core.multiPackIndex=false \
             -c pack.useBitmaps=false -c uploadpack.allowAnySHA1InWant=true upload-pack --strict",
            common.replace('\'', r"'\''")
        );
        self.fetch(&[], &[&upload, &common], id)
    }

    /// `-c` options carrying the settings in `REMOTE_KEYS` that git reads in the repository
    /// and not in the store: its own, and those a conditional include adds there.
    fn origin_options(&self) -> Vec<String> {
        let mut shared = settings(&self.store, REMOTE_KEYS);
        let added = settings(&self.common, REMOTE_KEYS)
            .into_iter()
            // Passed a second time, an HTTP header would be sent twice.
            .filter(|entry| match shared.iter().position(|seen| seen == entry) {
                Some(at) => {
                    shared.remove(at);
                    false
                }
                None => true,
            });
        as_options(added)
    }

    /// `-c` options carrying the repository's settings whose names match `pattern`, for a call
    /// on the store. A worker cannot write the config they come from.
    pub fn repo_options(&self, pattern: &str) -> Vec<String> {
        as_options(settings(&self.common, pattern).into_iter())
    }

    fn fetch_origin(&self, id: &str) -> bool {
        // The extension can be turned on during a run, and `config.worktree` can then name
        // a command.
        crate::common::refuse_worktree_config(&self.common).is_ok()
            && self.fetch(&self.origin_options(), &["origin"], id)
    }

    /// Copy into the store the commit that `wanted`, a full commit id or a tag, names in the
    /// repository `source`, a URL or a path from the main checkout, and return its id.
    pub fn fetch_from(&self, source: &str, wanted: &str) -> Option<String> {
        crate::common::refuse_worktree_config(&self.common).ok()?;
        let options = self.origin_options();
        let commit = wanted.len() == 40 && wanted.bytes().all(|b| b.is_ascii_hexdigit());
        let id = if commit {
            wanted.to_owned()
        } else {
            let tag = format!("refs/tags/{wanted}");
            // An annotated tag is listed twice, and the `^{}` line names its commit.
            let peeled = format!("{tag}^{{}}");
            let listed = self.ls_remote(&options, source, &[&tag, &peeled])?;
            let named = |name: &str| {
                listed.lines().find_map(|line| {
                    let (id, found) = line.split_once('\t')?;
                    (found == name).then(|| id.to_owned())
                })
            };
            named(&peeled).or_else(|| named(&tag))?
        };
        self.fetch(&options, &["--", source], &id).then_some(id)
    }

    /// Each tag of the repository `source` names whose name starts with `v`, with the commit it
    /// names, or None when `source` cannot be listed.
    pub fn version_tags(&self, source: &str) -> Option<BTreeMap<String, String>> {
        crate::common::refuse_worktree_config(&self.common).ok()?;
        let listed = self.ls_remote(&self.origin_options(), source, &["refs/tags/v*"])?;
        let mut tags = BTreeMap::new();
        for line in listed.lines() {
            let Some((id, name)) = line.split_once('\t') else {
                continue;
            };
            let Some(name) = name.strip_prefix("refs/tags/") else {
                continue;
            };
            // The `^{}` line of an annotated tag names its commit, and the other the tag.
            match name.strip_suffix("^{}") {
                Some(name) => {
                    tags.insert(name.to_owned(), id.to_owned());
                }
                None => {
                    tags.entry(name.to_owned()).or_insert_with(|| id.to_owned());
                }
            }
        }
        Some(tags)
    }

    /// The stdout of `git ls-remote` on `source`, run from the main checkout.
    fn ls_remote(&self, options: &[String], source: &str, patterns: &[&str]) -> Option<String> {
        let out = self
            .command()
            .arg("-C")
            .arg(&self.main)
            .args(options)
            .args(["ls-remote", "--", source])
            .args(patterns)
            .output()
            .ok()
            .filter(|out| out.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Copy the commit `id` from origin, or from the repository when origin does not give it.
    pub fn obtain(&self, id: &str) -> bool {
        self.fetch_origin(id) || self.fetch_local(id)
    }

    pub fn store(&self) -> &Path {
        &self.store
    }

    /// The files of the work tree `tree` that differ from the commit `id`, which the store holds,
    /// untracked ones included, one per line, as is each ignored file outside the folders
    /// `skip` but `.claude/bin`, which the launcher fills and a worker cannot write, and each
    /// submodule path outside them that holds anything, and each folder git cannot open. The
    /// index and excludes are the store's or the user's, so none a worker writes hides a file.
    /// The tree's attributes are off, since one can make a changed file compare equal: a file
    /// they or `core.autocrlf` convert differs.
    /// None when git fails, as one without `--attr-source` does.
    pub fn changes(&self, tree: &Path, id: &str, skip: &[String]) -> Option<String> {
        let index = self
            .store
            .join(format!("tree-index.{}", std::process::id()));
        let empty = self.read(&["hash-object", "-t", "tree", "/dev/null"])?;
        let attributes = format!("--attr-source={empty}");
        let unreadable = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let run = |args: &[&str]| -> Option<String> {
            let out = self
                .command()
                .args(["-c", "core.autocrlf=false", &attributes])
                .arg("-C")
                .arg(tree)
                .args(args)
                .env("GIT_WORK_TREE", tree)
                .env("GIT_INDEX_FILE", &index)
                // The warning below is matched in English.
                .env("LC_ALL", "C")
                .stderr(Stdio::piped())
                .output()
                .ok()?;
            // A listing skips a folder it cannot open, warns and still succeeds: that is no
            // empty folder, so it is listed as a change.
            for line in String::from_utf8_lossy(&out.stderr).lines() {
                if let Some(name) = line.split("could not open directory '").nth(1) {
                    let name = name.split('\'').next().unwrap_or_default();
                    // Both work-tree listings warn about the same folder.
                    unreadable
                        .borrow_mut()
                        .insert(format!("{} (git cannot open it)\n", name.escape_debug()));
                }
            }
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        };
        let compare = || -> Option<String> {
            run(&["read-tree", id])?;
            run(&["update-index", "-q", "--refresh"])?;
            let changed = run(&["diff-index", "--name-only", "--ignore-submodules=all", id])?;
            let outside: Vec<String> = skip
                .iter()
                .map(|dir| format!(":(exclude,literal){dir}"))
                .collect();
            // None of the listings looks inside a submodule's folder, so it must hold nothing.
            let mut args = vec!["ls-files", "-s", "-z", "--"];
            args.extend(outside.iter().map(String::as_str));
            let filled: Vec<String> = run(&args)?
                .split_terminator('\0')
                .filter_map(|entry| entry.strip_prefix("160000 ")?.split_once('\t'))
                .filter(|(_, path)| !blank(tree, path))
                .map(|(_, path)| format!("{}\n", path.escape_debug()))
                .collect();
            let untracked = run(&["ls-files", "--others", "--exclude-standard"])?;
            // Each ignored file too: the install may read an `.npmrc`, and an ignored
            // `.gitignore` can hide a package a workspace glob still installs.
            let mut args = vec![
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--",
            ];
            args.extend(outside.iter().map(String::as_str));
            args.push(":(exclude,literal).claude/bin");
            let ignored: Vec<String> = run(&args)?
                .split_terminator('\0')
                .map(|file| format!("{}\n", file.escape_debug()))
                .collect();
            Some(
                changed
                    + &untracked
                    + &ignored.concat()
                    + &filled.concat()
                    + &unreadable.borrow().iter().cloned().collect::<String>(),
            )
        };
        let found = compare();
        let _ = std::fs::remove_file(&index);
        found
    }

    /// Check the commit `id`, which the store holds, out at `dir`, replacing what is there. A
    /// checkout the store made at `dir` earlier moves to `id` in place, so that only the files
    /// that differ get a new mtime, which is all cargo judges a build's freshness by.
    pub fn checkout(&self, dir: &Path, id: &str) -> bool {
        if self.advance(dir, id) {
            return true;
        }
        self.remove_checkout(dir);
        self.command()
            .args(["worktree", "add", "--quiet", "--detach"])
            .arg(dir)
            .arg(id)
            .stderr(Stdio::inherit())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Move the checkout at `dir` to `id` and delete what it holds beyond that, and say whether
    /// it did. False when `dir` is not an entry this store made: its `.git` is a plain file
    /// naming an entry of the store, which names `dir` back. Git then runs as in `command`, on
    /// that entry, so a hook or a config the branch left in the tree is not read.
    fn advance(&self, dir: &Path, id: &str) -> bool {
        let is_file = |path: &Path| path.symlink_metadata().is_ok_and(|meta| meta.is_file());
        let link = dir.join(".git");
        // The type first: a read of a pipe would block.
        if dir.is_symlink() || !is_file(&link) {
            return false;
        }
        let Ok(text) = std::fs::read_to_string(&link) else {
            return false;
        };
        // Git writes the paths it resolved, or ones relative to the file that holds them, where
        // `dir` and the store keep a link or a `..` of the state directory's path.
        let entry = dir.join(
            text.trim_end_matches('\n')
                .strip_prefix("gitdir: ")
                .unwrap_or(""),
        );
        let named_back = || {
            let back = std::fs::read_to_string(entry.join("gitdir")).ok()?;
            let back = entry.join(back.trim_end_matches('\n'));
            Some(back.canonicalize().ok()? == link.canonicalize().ok()?)
        };
        let (Ok(dir), Ok(store), Ok(entry)) = (
            dir.canonicalize(),
            self.store.canonicalize(),
            entry.canonicalize(),
        ) else {
            return false;
        };
        let entry = entry.as_path();
        let ours = entry.parent() == Some(store.join("worktrees").as_path())
            && is_file(&entry.join("commondir"))
            && std::fs::read_to_string(entry.join("commondir"))
                .is_ok_and(|text| text.trim_end() == "../..")
            && named_back() == Some(true)
            // What the last run's code could write into the entry: its sparse and per-worktree
            // settings, and a submodule's git directory.
            && ["config.worktree", "info/sparse-checkout", "modules"]
                .iter()
                .all(|name| entry.join(name).symlink_metadata().is_err());
        if !ours {
            return false;
        }
        // A submodule's files are not the checkout's to reset: a fresh one starts them empty. The
        // head's own tree says whether it holds one, not the old head's files on disk.
        let Some(tree) = self.read(&["ls-tree", "-r", "-z", id]) else {
            return false;
        };
        if tree
            .split_terminator('\0')
            .any(|record| record.starts_with("160000 "))
        {
            return false;
        }
        let dir = dir.as_path();
        let git = || {
            let mut command = self.command();
            command
                .env("GIT_DIR", entry)
                .env("GIT_WORK_TREE", dir)
                .current_dir(dir);
            command
        };
        let run = |args: &[&str]| {
            git()
                .args(args)
                .stderr(Stdio::inherit())
                .status()
                .is_ok_and(|status| status.success())
        };
        // Every entry plain: a skip-worktree or assume-unchanged flag the last run's code set
        // would keep an edited file out of the refresh and the checkout.
        let Ok(flags) = git().args(["ls-files", "-v", "-z"]).output() else {
            return false;
        };
        if !flags.status.success()
            || String::from_utf8_lossy(&flags.stdout)
                .split_terminator('\0')
                .any(|record| !record.starts_with("H "))
        {
            return false;
        }
        // A file is only reused as its raw blob when nothing converts it on checkout: neither head
        // holds an attributes file and no filter is configured. Otherwise the file on disk could
        // differ from what a fresh checkout writes, or a correct one would be rewritten each run.
        let Some(old) = std::fs::read_to_string(entry.join("HEAD"))
            .ok()
            .map(|head| head.trim_end().to_owned())
            .filter(|head| head.len() == 40 && head.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            return false;
        };
        let Some(before) = self.read(&["ls-tree", "-r", "-z", &old]) else {
            return false;
        };
        let attributes = |records: &str| {
            records.split_terminator('\0').any(|record| {
                record
                    .rsplit(['/', '\t'])
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(".gitattributes"))
            })
        };
        // Exit 1 is no match; any other is a filter, or a config git cannot read.
        let no_filter = git()
            .args(["config", "--name-only", "--get-regexp", "^filter\\."])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.code() == Some(1));
        if attributes(&before) || attributes(&tree) || !no_filter {
            return false;
        }
        // The untracked and ignored files go first, an attributes file among them. The index's
        // cached stat is not trusted: it is dropped, and every file is hashed as its raw bytes,
        // so a file whose bytes differ from its blob stays dirty and the checkout rewrites it. A
        // file that matches keeps its mtime. Exit 1 means a file differs.
        let Some(empty) = self.read(&["hash-object", "-t", "tree", "/dev/null"]) else {
            return false;
        };
        run(&["clean", "-ffdxq"])
            && run(&["read-tree", &old])
            && {
                let _ = git()
                    .args(["-c", "core.autocrlf=false"])
                    .arg(format!("--attr-source={empty}"))
                    .args(["update-index", "-q", "--refresh"])
                    .stderr(Stdio::inherit())
                    .status();
                run(&["checkout", "--quiet", "--force", "--detach", id])
            }
            && run(&["clean", "-ffdxq"])
    }

    pub fn remove_checkout(&self, dir: &Path) {
        // What stays behind makes the next checkout fail, which says so.
        let _ = std::fs::remove_dir_all(dir);
        // Its own entry alone: a prune could take another run's half-made one. Forced twice,
        // since a run killed during `worktree add` leaves its entry locked.
        let _ = self
            .command()
            .args(["worktree", "remove", "--force", "--force"])
            .arg(dir)
            // The caller may stand in `dir`, now gone, where git cannot start.
            .current_dir(&self.store)
            .status();
    }

    pub fn is_ancestor(&self, commit: &str, of: &str) -> bool {
        self.read(&["merge-base", "--is-ancestor", commit, of])
            .is_some()
    }

    /// Merge `rev` into `trunk` in memory.
    pub fn merge(&self, trunk: &str, rev: &str) -> Merge {
        self.merge_tree(&[], &[], '\n', trunk, rev)
    }

    /// `merge` with rename detection off, so that no side's edit lands on another path, with
    /// the trunk's attributes, and with each conflicting path as it is, unquoted.
    pub fn merge_without_renames(&self, ours: &str, trunk: &str) -> Merge {
        // A bare repository reads no `.gitattributes` unasked, so a `-merge` file would merge by
        // lines; an older git ignores `attr.tree`. The renames setting stands in for
        // `merge-tree -X`, which is younger than `--write-tree`.
        let attributes = format!("attr.tree={trunk}");
        let config = ["-c", "merge.renames=false", "-c", &attributes];
        self.merge_tree(&config, &["-z"], '\0', ours, trunk)
    }

    fn merge_tree(
        &self,
        config: &[&str],
        options: &[&str],
        end: char,
        ours: &str,
        theirs: &str,
    ) -> Merge {
        let mut command = self.command();
        command
            .args(config)
            .args(["merge-tree", "--write-tree", "--name-only"])
            .args(options)
            .args([ours, theirs]);
        let Ok(out) = command.output() else {
            return Merge::Failed;
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut fields = stdout.split(end);
        // Exit 1 means a conflict only when the first field is the merged tree's id: git also
        // exits 1, with no id, on a rev it cannot merge.
        let tree = fields
            .next()
            .filter(|tree| tree.len() >= 40 && tree.bytes().all(|b| b.is_ascii_hexdigit()));
        match (out.status.code(), tree) {
            (Some(0), Some(tree)) => Merge::Clean(tree.to_owned()),
            (Some(1), Some(tree)) => {
                let paths = fields.take_while(|path| !path.is_empty());
                Merge::Conflicts(tree.to_owned(), paths.map(str::to_owned).collect())
            }
            _ => Merge::Failed,
        }
    }

    /// The commit `origin` has on `branch`, as `ls-remote` reads it (a worker can rewrite the
    /// tracking ref), copied into the store. None when origin has no such branch.
    pub fn origin_tip(&self, branch: &str) -> Result<Option<String>, String> {
        // Checked at each call: the extension can be turned on after a worker launched, and
        // git then reads `config.worktree`, whose ssh command or upload-pack it would run.
        crate::common::refuse_worktree_config(&self.common)?;
        let head = format!("refs/heads/{branch}");
        let listed = self
            .command()
            .arg("-C")
            .arg(&self.main)
            .args(self.origin_options())
            .args(["ls-remote", "origin", &head])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .ok_or_else(|| format!("ls-remote origin {branch} failed"))?;
        // The pattern matches by suffix, so only the exact name counts.
        let Some(tip) = String::from_utf8_lossy(&listed.stdout)
            .lines()
            .find_map(|line| Some(line.split_once('\t').filter(|(_, name)| *name == head)?.0))
            .map(str::to_owned)
        else {
            return Ok(None);
        };
        if !self.fetch_origin(&tip) {
            return Err(format!("fetch origin {branch} failed"));
        }
        Ok(Some(tip))
    }
}

/// The entries `name\nvalue` of the repository `dir` whose names match `pattern`.
fn settings(dir: &Path, pattern: &str) -> Vec<String> {
    let out = git()
        .args(["config", "--null", "--get-regexp", pattern])
        .env("GIT_DIR", dir)
        .env("GIT_COMMON_DIR", dir)
        .output();
    let out = out.map(|out| out.stdout).unwrap_or_default();
    String::from_utf8_lossy(&out)
        .split_terminator('\0')
        .map(str::to_owned)
        .collect()
}

fn as_options(entries: impl Iterator<Item = String>) -> Vec<String> {
    entries
        .flat_map(|entry| ["-c".to_owned(), entry.replacen('\n', "=", 1)])
        .collect()
}

/// A sandbox that binds over a missing denied path can leave an empty file at `path`, where a
/// directory goes.
pub fn remove_leftover(path: &Path) {
    let leftover = |file: std::fs::Metadata| file.is_file() && file.len() == 0;
    if path.symlink_metadata().is_ok_and(leftover) {
        let _ = std::fs::remove_file(path);
    }
}

/// Make the empty store at `store`. Built aside and renamed, so that two first runs cannot meet
/// in a half-made one.
fn create(work: &Path, store: &Path) -> Option<()> {
    // The time too: a pid is unique in one pid namespace only.
    let time = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let name = format!("store.git.{}.{}", std::process::id(), time.as_nanos());
    let aside = work.join(name);
    std::fs::create_dir_all(work).ok()?;
    let made = Command::new("git")
        .args(["init", "--quiet", "--bare", "--template="])
        .arg(&aside)
        .env_remove("GIT_DIR")
        .status()
        .ok()?;
    // A rename onto the store another run made fails, and that store serves.
    if !made.success() || std::fs::rename(&aside, store).is_err() {
        let _ = std::fs::remove_dir_all(&aside);
    }
    store.join("HEAD").is_file().then_some(())
}
