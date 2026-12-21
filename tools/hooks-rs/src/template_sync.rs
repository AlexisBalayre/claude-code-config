//! `template-sync <tag>`: merge what the template changed between the locked release and `<tag>`
//! into this checkout. It commits nothing. The template is read in the lead's own store, since a
//! worker can write this repository's objects.

use crate::common::{agent_work, pin_repository, write_nofollow, Config};
use crate::pinned::Pinned;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

const REPO: &str = "https://github.com/AlexisBalayre/claude-code-config";
/// Where `TEMPLATE_HOME` is empty: what something runs or reads at its template path.
const HOME: &str = ".claude .github tools setup.sh .gitignore .env.example AGENTS.md CLAUDE.md \
                    docs/conventions docs/workflow.md docs/explanation/claude-directory.md \
                    plugins/guards/worker plugins/lead-board";
const VENDOR: &str = "vendor/claude-code-config";
const LOCK: &str = ".claude/template.lock";
const SETTINGS: &str = ".claude/settings.json";
const LINK: &str = "120000";
const EXEC: &str = "100755";
const FILE: &str = "100644";

/// A file of a template commit.
#[derive(PartialEq)]
struct Tracked {
    mode: String,
    oid: String,
}

/// A file's content; a link's is its target.
#[derive(PartialEq)]
struct Entry {
    mode: &'static str,
    data: Vec<u8>,
}

enum Local {
    Absent,
    Found(Entry),
    /// Why nothing may be read or written there.
    Blocked(&'static str),
}

/// Exit 1 on a conflict, or on a file it cannot merge or write; 2 when it stops.
pub fn run(args: &[String]) {
    let [tag] = args else {
        eprintln!("usage: claude-hooks template-sync <tag>");
        exit(2)
    };
    pin_repository("template-sync");
    match sync(tag) {
        Ok(true) => {}
        Ok(false) => exit(1),
        Err(reason) => {
            eprintln!("template-sync: {reason}");
            exit(2)
        }
    }
}

fn run_git(mut command: Command, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = command
        .args(args)
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git {}: {}", args.join(" "), said.trim_end()));
    }
    Ok(out.stdout)
}

/// git in the checkout being synced.
fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = crate::pinned::git();
    command.arg("-C").arg(root);
    run_git(command, args)
}

fn line(root: &Path, args: &[&str]) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&git(root, args)?)
        .trim_end()
        .to_owned())
}

/// Fetch `reference`, a tag or a full commit id, into the store and return its commit.
fn fetch(store: &Pinned, repo: &str, reference: &str) -> Result<String, String> {
    // A colon or a leading dash would make a refspec or an option of it.
    let plain = |c: char| c.is_ascii_alphanumeric() || "._/-".contains(c);
    if reference.is_empty() || reference.starts_with('-') || !reference.chars().all(plain) {
        return Err(format!("'{reference}' is not a tag or a commit"));
    }
    store
        .fetch_from(repo, reference)
        .ok_or_else(|| format!("cannot fetch '{reference}' from {repo}"))
}

/// The files of `commit`, under names a disk writes as they are.
fn tree(store: &Pinned, commit: &str) -> Result<BTreeMap<PathBuf, Tracked>, String> {
    let args = ["ls-tree", "-r", "-z", "--full-tree", commit];
    let listed = run_git(store.command(), &args)?;
    let mut files = BTreeMap::new();
    let mut folded = BTreeSet::new();
    for record in listed.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let tab = record.iter().position(|b| *b == b'\t');
        let (meta, path) = record.split_at(tab.ok_or("git ls-tree: no path")?);
        let meta = String::from_utf8_lossy(meta);
        let mut fields = meta.split(' ');
        if let (Some(mode), Some("blob"), Some(oid)) = (fields.next(), fields.next(), fields.next())
        {
            let path = &path[1..];
            // The store's fsck has already refused a `.git` part.
            let plain = path
                .split(|b| *b == b'/')
                .all(crate::plugin_export::plain_part);
            // macOS takes two names that differ only in case for one.
            if !plain || !folded.insert(path.to_ascii_lowercase()) {
                let shown = crate::plugin_export::shown(path);
                return Err(format!(
                    "the template holds the path {shown}, which a disk could write elsewhere"
                ));
            }
            let path = PathBuf::from(std::ffi::OsString::from_vec(path.to_vec()));
            let mode = mode.to_owned();
            let oid = oid.to_owned();
            files.insert(path, Tracked { mode, oid });
        }
    }
    Ok(files)
}

fn entry(store: &Pinned, tracked: &Tracked) -> Result<Entry, String> {
    let mode = match tracked.mode.as_str() {
        LINK => LINK,
        EXEC => EXEC,
        _ => FILE,
    };
    let data = run_git(store.command(), &["cat-file", "blob", &tracked.oid])?;
    Ok(Entry { mode, data })
}

/// What the checkout holds at `path`, reached through no link.
fn local(root: &Path, path: &Path) -> Result<Local, String> {
    let fail = |error: std::io::Error| format!("{}: {error}", path.display());
    let mut at = root.to_path_buf();
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        let found = match fs::symlink_metadata(&at) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Local::Absent),
            found => found.map_err(fail)?,
        };
        if parts.peek().is_some() {
            if !found.is_dir() {
                return Ok(Local::Blocked("a folder of its path is a file or a link"));
            }
        } else if found.is_symlink() {
            let data = fs::read_link(&at)
                .map_err(fail)?
                .into_os_string()
                .into_vec();
            return Ok(Local::Found(Entry { mode: LINK, data }));
        } else if !found.is_file() {
            return Ok(Local::Blocked("it is a folder"));
        } else if found.nlink() > 1 {
            return Ok(Local::Blocked("it has another hard link"));
        } else {
            // The bit git goes by.
            let exec = found.permissions().mode() & 0o100 != 0;
            let mode = if exec { EXEC } else { FILE };
            let data = fs::read(&at).map_err(fail)?;
            return Ok(Local::Found(Entry { mode, data }));
        }
    }
    Ok(Local::Blocked("it is the checkout itself"))
}

/// Whether git ignores `path`, which it says of no tracked file.
fn ignored(root: &Path, path: &Path) -> Result<bool, String> {
    let status = crate::pinned::git()
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "-q", "--"])
        // Keeps a leading colon from reading as pathspec magic.
        .arg(Path::new(".").join(path))
        .status()
        .map_err(|error| format!("git check-ignore: {error}"))?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!("git check-ignore failed on {}", path.display())),
    }
}

/// Refuse a checkout whose files can differ from their blobs with no edit: each would pass for
/// one you changed.
fn comparable(root: &Path, paths: &BTreeSet<PathBuf>) -> Result<(), String> {
    for key in ["core.fileMode", "core.symlinks"] {
        // Exit 1, for an unset key, is git's default: true.
        let off = git(root, &["config", "--type=bool", "--get", key])
            .is_ok_and(|value| value.starts_with(b"false"));
        if off {
            return Err(format!(
                "{key} is false here, so an unedited file can read as edited"
            ));
        }
    }
    let listed = git(root, &["ls-files", "-s", "-v", "-z"])?;
    let (mut files, mut blobs) = (Vec::new(), Vec::new());
    for record in listed.split(|b| *b == 0) {
        let Some(tab) = record.iter().position(|b| *b == b'\t') else {
            continue;
        };
        let (meta, path) = record.split_at(tab);
        let path = Path::new(std::ffi::OsStr::from_bytes(&path[1..]));
        if !paths.contains(path) {
            continue;
        }
        let meta = String::from_utf8_lossy(meta);
        let mut fields = meta.split(' ');
        let (tag, mode) = (fields.next(), fields.next().unwrap_or_default());
        // A skip-worktree or assume-unchanged flag hides an edit from status and diff.
        if tag != Some("H") {
            return Err(format!(
                "git hides changes to {} (skip-worktree or assume-unchanged)",
                path.display()
            ));
        }
        // A link's blob is its target, which hash-object would follow.
        if mode.starts_with("100") {
            files.push(path.to_owned());
            blobs.push(fields.next().unwrap_or_default().to_owned());
        }
    }
    let mut command = crate::pinned::git();
    command.arg("-C").arg(root);
    command.args(["hash-object", "--no-filters", "--"]);
    command.args(&files);
    let hashed = String::from_utf8_lossy(&run_git(command, &[])?).into_owned();
    for ((path, blob), raw) in files.iter().zip(&blobs).zip(hashed.lines()) {
        if blob != raw {
            return Err(format!(
                "git converts {} on checkout (line endings, ident or a filter)",
                path.display()
            ));
        }
    }
    Ok(())
}

/// The id git would give `data` at `path`, through the filters and attributes of `options`.
fn oid(root: &Path, options: &[&std::ffi::OsStr], data: &[u8]) -> Result<Vec<u8>, String> {
    let fail = |error: std::io::Error| format!("git hash-object: {error}");
    let mut child = crate::pinned::git()
        .arg("-C")
        .arg(root)
        .args(["hash-object", "--stdin"])
        .args(options)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(fail)?;
    // It prints nothing before the end of its input, and closing the pipe ends it.
    let fed = child.stdin.take().map(|mut pipe| pipe.write_all(data));
    let out = child.wait_with_output().map_err(fail)?;
    fed.transpose().map_err(fail)?;
    if !out.status.success() {
        return Err("git hash-object failed".into());
    }
    Ok(out.stdout)
}

/// Write `entry` where `local` found a file, a link or nothing.
fn put(root: &Path, path: &Path, entry: &Entry) -> Result<(), String> {
    let at = root.join(path);
    if entry.mode != LINK {
        // An attribute the checkout holds, such as `ident`, makes `git diff` show other bytes
        // than those that run. The run changes no rule file, so this view stays git diff's.
        let mut here = std::ffi::OsString::from("--path=");
        here.push(path);
        let raw = oid(root, &["--no-filters".as_ref()], &entry.data)?;
        if oid(root, &[&here], &entry.data)? != raw {
            return Err(format!(
                "git would not show {} as written (a .gitattributes rule or a filter), so it is not",
                path.display()
            ));
        }
    }
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(at.parent().unwrap_or(root))?;
        let link = fs::symlink_metadata(&at).is_ok_and(|found| found.is_symlink());
        if link || (entry.mode == LINK && at.exists()) {
            fs::remove_file(&at)?;
        }
        if entry.mode == LINK {
            let target = std::ffi::OsStr::from_bytes(&entry.data);
            return std::os::unix::fs::symlink(target, &at);
        }
        write_nofollow(&at, &entry.data)?;
        let mut permissions = fs::metadata(&at)?.permissions();
        let mode = permissions.mode();
        permissions.set_mode(if entry.mode == EXEC {
            mode | ((mode & 0o444) >> 2)
        } else {
            mode & !0o111
        });
        fs::set_permissions(&at, permissions)
    };
    write().map_err(|error| format!("{}: {error}", path.display()))
}

/// Delete the file at `path`, and each folder that leaves empty: the new release may have a
/// file where one stood.
fn remove(root: &Path, path: &Path) -> Result<(), String> {
    fs::remove_file(root.join(path)).map_err(|error| format!("{}: {error}", path.display()))?;
    for folder in path.ancestors().skip(1) {
        if folder.as_os_str().is_empty() || fs::remove_dir(root.join(folder)).is_err() {
            break;
        }
    }
    Ok(())
}

/// `git merge-file` of the three texts, and whether it left no conflict markers.
fn merge(store: &Pinned, texts: [&[u8]; 3], labels: [&str; 3]) -> Result<(Vec<u8>, bool), String> {
    // In the lead's store, where no worker can swap a text or plant a link.
    let dir = store
        .store()
        .join(format!("template-sync-{}", std::process::id()));
    // A killed run of the same pid can leave one.
    let _ = fs::remove_dir_all(&dir);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?;
    let merged = (|| {
        let mut command = store.command();
        command.args(["merge-file", "-p"]).stderr(Stdio::piped());
        for label in labels {
            command.args(["-L", label]);
        }
        for (name, text) in ["local", "base", "new"].into_iter().zip(texts) {
            fs::write(dir.join(name), text)?;
            command.arg(dir.join(name));
        }
        command.output()
    })();
    let _ = fs::remove_dir_all(&dir);
    let out = merged.map_err(|error| format!("git merge-file: {error}"))?;
    // The status counts the conflicts, up to 127; an error is above that.
    match out.status.code() {
        Some(conflicts @ 0..=127) => Ok((out.stdout, conflicts == 0)),
        _ => Err(format!(
            "git merge-file: {}",
            String::from_utf8_lossy(&out.stderr).trim_end()
        )),
    }
}

/// Bring the file at `path` from `base` to `new`, keeping local changes. False on a conflict, or
/// a file it cannot merge or write.
fn apply(
    store: &Pinned,
    root: &Path,
    path: &Path,
    base: Option<Entry>,
    new: Option<Entry>,
    local: Local,
    labels: [&str; 3],
) -> Result<bool, String> {
    let shown = path.display();
    let local = match local {
        Local::Blocked(why) => {
            println!("kept {shown}: {why}");
            return Ok(false);
        }
        Local::Found(found) => Some(found),
        Local::Absent => None,
    };
    if local == new {
        return Ok(true);
    }
    // Neither `git status` nor `git diff` would show a change there.
    if ignored(root, path)? {
        println!("kept {shown}: git ignores it");
        return Ok(false);
    }
    let Some(new) = new else {
        if local == base {
            remove(root, path)?;
            println!("removed {shown}");
        } else if local.is_some() {
            println!("kept {shown}: the template removed it, and you changed it");
        }
        return Ok(true);
    };
    let Some(local) = local else {
        if base.is_some() {
            println!("kept {shown} deleted: the template changed it");
            return Ok(true);
        }
        put(root, path, &new)?;
        println!("added {shown}");
        return Ok(true);
    };
    if Some(&local) == base.as_ref() {
        put(root, path, &new)?;
        println!("updated {shown}");
        return Ok(true);
    }
    let linked = |entry: &Entry| entry.mode == LINK;
    if linked(&local) || linked(&new) || base.as_ref().is_some_and(linked) {
        println!("kept {shown}: a link, or a file in place of one, changed on both sides");
        return Ok(false);
    }
    let (old, old_mode) = base
        .as_ref()
        .map_or((&[][..], local.mode), |b| (&b.data[..], b.mode));
    let mode = if old_mode == new.mode {
        local.mode
    } else {
        new.mode
    };
    let (data, clean) = if local.data == old {
        (new.data, true)
    } else if new.data == old {
        (local.data, true)
    } else if [&local.data[..], old, &new.data[..]]
        .iter()
        .any(|text| text.contains(&0))
    {
        println!("kept {shown}: a binary file changed on both sides");
        return Ok(false);
    } else {
        merge(store, [&local.data, old, &new.data], labels)?
    };
    put(root, path, &Entry { mode, data })?;
    println!("{} {shown}", if clean { "merged" } else { "CONFLICT" });
    Ok(clean)
}

/// Move the copy an older `HOME` left under `vendor/` to `path`, where nothing stands yet, so it
/// is merged like any other file of its home.
fn rehome(root: &Path, path: &Path) -> Result<(), String> {
    if !matches!(local(root, path)?, Local::Absent) {
        return Ok(());
    }
    let vendored = Path::new(VENDOR).join(path);
    let Local::Found(found) = local(root, &vendored)? else {
        return Ok(());
    };
    if ignored(root, path)? {
        println!(
            "kept {}: git ignores {}",
            vendored.display(),
            path.display()
        );
        return Ok(());
    }
    put(root, path, &found)?;
    remove(root, &vendored)?;
    println!("moved {} to {}", vendored.display(), path.display());
    Ok(())
}

/// The lock lines that pin the `claude-hooks` release of the template commit `new`: the newest
/// `vX.Y.Z` tag it contains, and the hash that release's SHA256SUMS gives each platform. Empty,
/// with a warning, when there is no such release to pin.
fn hooks_pin(store: &Pinned, repo: &str, new: &str, url: &str) -> Result<String, String> {
    let unpinned = |why: &str| {
        eprintln!("Warning: {why}: {LOCK} pins no claude-hooks binary");
        Ok(String::new())
    };
    // The URL setup.sh takes a tag's assets from.
    let Some(releases) = url.strip_suffix("/latest/download") else {
        return unpinned("HOOKS_RELEASE_URL does not end in /latest/download");
    };
    let tags = store
        .version_tags(repo)
        .ok_or_else(|| format!("cannot list the tags of {repo}"))?;
    let mut releasing: Vec<_> = tags
        .iter()
        .filter_map(|(tag, commit)| Some((crate::next_version::parse(tag)?, tag, commit)))
        .collect();
    releasing.sort();
    let found = releasing
        .iter()
        .rev()
        .find(|(_, _, commit)| store.is_ancestor(commit, new));
    let Some((_, tag, _)) = found else {
        return unpinned("the template has no vX.Y.Z tag at or before this commit");
    };
    let from = format!("{releases}/download/{tag}/SHA256SUMS");
    let out = Command::new("curl")
        .args(["-fsSL", "--", &from])
        .output()
        .map_err(|error| format!("curl: {error}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        if said.contains("error: 404") {
            return unpinned(&format!("release {tag} has no SHA256SUMS"));
        }
        return Err(format!("could not fetch {from}: {}", said.trim_end()));
    }
    let hashes: String = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let (hash, name) = line.split_once(' ')?;
            // The second separator is a space, or `*` for a binary read.
            let platform = name.get(1..)?.strip_prefix("claude-hooks-")?;
            let hex = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
            let plain = |c: char| c.is_ascii_alphanumeric() || "_-".contains(c);
            (hex && platform.chars().all(plain))
                .then(|| format!("HOOKS_SHA256_{platform}={hash}\n"))
        })
        .collect();
    if hashes.is_empty() {
        return unpinned(&format!(
            "SHA256SUMS of release {tag} lists no claude-hooks binary"
        ));
    }
    Ok(format!("HOOKS_TAG={tag}\n{hashes}"))
}

/// What a run never writes or removes, only prints the diff of: your settings, and the
/// attributes that say what `git diff` shows.
fn by_hand(path: &Path) -> bool {
    // A case-insensitive disk would take another spelling for the same file.
    path.to_string_lossy().eq_ignore_ascii_case(SETTINGS)
        || path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(".gitattributes"))
}

fn sync(tag: &str) -> Result<bool, String> {
    let root = PathBuf::from(line(Path::new("."), &["rev-parse", "--show-toplevel"])?);
    let config = Config::load_main(&root);
    let or = |key: &str, default: &str| {
        Some(config.get(key))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| default.to_owned())
    };
    let trunk = or("GIT_TRUNK", "main");
    if line(&root, &["branch", "--show-current"])? == trunk {
        return Err(format!("run it on a branch, not on {trunk}"));
    }
    let status = ["status", "--porcelain", "--untracked-files=normal"];
    if !git(&root, &status)?.is_empty() {
        return Err("commit or remove your changes first, so the diff is the sync alone".into());
    }
    let lock = fs::read_to_string(root.join(LOCK)).unwrap_or_default();
    let locked = |key: &str| {
        lock.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim)
    };
    let from = locked("TEMPLATE_TAG").ok_or_else(|| {
        format!("write TEMPLATE_TAG=<the tag or commit this repository copied> in {LOCK}, and commit it")
    })?;
    let repo = or("TEMPLATE_REPO", REPO);
    if repo.starts_with('-') {
        return Err(format!("TEMPLATE_REPO '{repo}' is not a URL or a path"));
    }
    let common = PathBuf::from(crate::pinned::common_dir(".")?);
    let work = agent_work(&root).ok_or("no state folder for the store: set HOME")?;
    let store = Pinned::new(&common, &work)
        .ok_or_else(|| format!("could not set up a git store under {}", work.display()))?;
    let base = fetch(&store, &repo, from)?;
    if locked("TEMPLATE_COMMIT").is_some_and(|commit| commit != base) {
        return Err(format!(
            "{from} no longer names the commit {LOCK} holds: the template moved the tag"
        ));
    }
    let new = fetch(&store, &repo, tag)?;
    // Before any write, so a release it cannot fetch leaves the checkout as it was.
    let pin = hooks_pin(&store, &repo, &new, &config.get("HOOKS_RELEASE_URL"))?;
    let (before, after) = (tree(&store, &base)?, tree(&store, &new)?);
    let homes = or("TEMPLATE_HOME", HOME);
    let labels = [
        "local".to_owned(),
        format!("template {from}"),
        format!("template {tag}"),
    ];
    let mut clean = true;
    let all: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let mut paths: Vec<_> = all.into_iter().collect();
    // Removals first: a new name can differ from a gone one only in case, or take the place of
    // its folder. Then each `.gitignore`, outermost first, so no file is written before the
    // rule that hides it.
    paths.sort_by_key(|path| {
        let rules = path.file_name() == Some(".gitignore".as_ref());
        (after.contains_key(*path), !rules, path.components().count())
    });
    let placed = |path: &Path| {
        let home = homes.split_whitespace().any(|home| path.starts_with(home));
        let dest = if home {
            path.to_owned()
        } else {
            Path::new(VENDOR).join(path)
        };
        (home, dest)
    };
    comparable(&root, &paths.iter().map(|path| placed(path).1).collect())?;
    // Before any write, so a run that stops midway has shown them.
    let held: Vec<_> = paths
        .iter()
        .filter(|path| by_hand(path) && before.get(**path) != after.get(**path))
        .collect();
    // With no path, git would diff every file.
    if !held.is_empty() {
        let mut command = store.command();
        command.args(["--literal-pathspecs", "diff", "--no-color", "--text"]);
        command.args(["--no-ext-diff", "--no-textconv", &base, &new, "--"]);
        command.args(held);
        let diff = run_git(command, &[])?;
        println!(
            "\nThe template changed files that are never written; apply what you want by hand:"
        );
        crate::plugin_export::print_lines(&mut std::io::stdout().lock(), &diff)
            .map_err(|error| format!("stdout: {error}"))?;
    }
    for path in paths {
        if by_hand(path) || path.to_string_lossy().eq_ignore_ascii_case(LOCK) {
            continue;
        }
        let (home, dest) = placed(path);
        let (old, next) = (before.get(path), after.get(path));
        if home {
            rehome(&root, path)?;
        }
        // The vendored copy is kept whole, so a file it lacks is written even unchanged.
        if old == next && home {
            continue;
        }
        let found = local(&root, &dest)?;
        if old == next && !matches!(found, Local::Absent) {
            continue;
        }
        let read = |tracked: Option<&Tracked>| tracked.map(|t| entry(&store, t)).transpose();
        // A vendored file that is missing has no local change to keep.
        let base = match found {
            Local::Absent if !home => None,
            _ => read(old)?,
        };
        let labels = [&labels[0][..], &labels[1], &labels[2]];
        clean &= apply(&store, &root, &dest, base, read(next)?, found, labels)?;
    }
    write_nofollow(
        &root.join(LOCK),
        format!("TEMPLATE_TAG={tag}\nTEMPLATE_COMMIT={new}\n{pin}").as_bytes(),
    )
    .map_err(|error| format!("{LOCK}: {error}"))?;
    Ok(clean)
}
