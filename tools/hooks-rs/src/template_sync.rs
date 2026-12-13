//! `template-sync <tag>`: merge what the template changed between the locked release and `<tag>`
//! into this checkout. It commits nothing.

use crate::common::{pin_repository, write_nofollow, Config};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{exit, Stdio};

const REPO: &str = "https://github.com/AlexisBalayre/claude-code-config";
/// Where `TEMPLATE_HOME` is empty: what something runs or reads at its template path.
const HOME: &str = ".claude .github tools setup.sh .gitignore .env.example AGENTS.md CLAUDE.md \
                    docs/conventions docs/workflow.md";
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

/// Exit 1 when a file is left for the user to resolve, 2 when nothing could be synced.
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

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = crate::pinned::git()
        .arg("-C")
        .arg(root)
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

fn line(root: &Path, args: &[&str]) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&git(root, args)?)
        .trim_end()
        .to_owned())
}

/// Fetch `reference`, a tag or a full commit id, and return its commit.
fn fetch(root: &Path, repo: &str, reference: &str) -> Result<String, String> {
    // A colon or a leading dash would make a refspec or an option of it.
    let plain = |c: char| c.is_ascii_alphanumeric() || "._/-".contains(c);
    if reference.is_empty() || reference.starts_with('-') || !reference.chars().all(plain) {
        return Err(format!("'{reference}' is not a tag or a commit"));
    }
    let commit = reference.len() == 40 && reference.bytes().all(|b| b.is_ascii_hexdigit());
    let wanted = if commit {
        reference.to_owned()
    } else {
        format!("refs/tags/{reference}")
    };
    let fsck = "fetch.fsckObjects=true";
    git(
        root,
        &[
            "-c",
            fsck,
            "fetch",
            "--quiet",
            "--no-tags",
            "--",
            repo,
            &wanted,
        ],
    )?;
    line(root, &["rev-parse", "--verify", "FETCH_HEAD^{commit}"])
}

fn tree(root: &Path, commit: &str) -> Result<BTreeMap<PathBuf, Tracked>, String> {
    let listed = git(root, &["ls-tree", "-r", "-z", "--full-tree", commit])?;
    let mut files = BTreeMap::new();
    for record in listed.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let tab = record.iter().position(|b| *b == b'\t');
        let (meta, path) = record.split_at(tab.ok_or("git ls-tree: no path")?);
        let meta = String::from_utf8_lossy(meta);
        let mut fields = meta.split(' ');
        if let (Some(mode), Some("blob"), Some(oid)) = (fields.next(), fields.next(), fields.next())
        {
            let path = PathBuf::from(std::ffi::OsString::from_vec(path[1..].to_vec()));
            if path
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(format!("the template holds the path {}", path.display()));
            }
            let mode = mode.to_owned();
            let oid = oid.to_owned();
            files.insert(path, Tracked { mode, oid });
        }
    }
    Ok(files)
}

fn entry(root: &Path, tracked: &Tracked) -> Result<Entry, String> {
    let mode = match tracked.mode.as_str() {
        LINK => LINK,
        EXEC => EXEC,
        _ => FILE,
    };
    let data = git(root, &["cat-file", "blob", &tracked.oid])?;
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
            let exec = found.permissions().mode() & 0o111 != 0;
            let mode = if exec { EXEC } else { FILE };
            let data = fs::read(&at).map_err(fail)?;
            return Ok(Local::Found(Entry { mode, data }));
        }
    }
    Ok(Local::Blocked("it is the checkout itself"))
}

/// Write `entry` where `local` found a file, a link or nothing.
fn put(root: &Path, path: &Path, entry: &Entry) -> Result<(), String> {
    let at = root.join(path);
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

/// `git merge-file` of the three texts, and whether it left no conflict markers.
fn merge(root: &Path, texts: [&[u8]; 3], labels: [&str; 3]) -> Result<(Vec<u8>, bool), String> {
    // Under the git directory, which only this user writes and git never lists.
    let name = format!("template-sync-{}", std::process::id());
    let args = ["rev-parse", "--path-format=absolute", "--git-path", &name];
    let dir = PathBuf::from(line(root, &args)?);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?;
    let merged = (|| {
        let mut command = crate::pinned::git();
        command.args(["merge-file", "-p"]);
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

/// Bring the file at `path` from `base` to `new`, keeping local changes. False when the user has
/// something to resolve.
fn apply(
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
    let Some(new) = new else {
        if local == base {
            fs::remove_file(root.join(path)).map_err(|error| format!("{shown}: {error}"))?;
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
        merge(root, [&local.data, old, &new.data], labels)?
    };
    put(root, path, &Entry { mode, data })?;
    println!("{} {shown}", if clean { "merged" } else { "CONFLICT" });
    Ok(clean)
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
    if !git(&root, &["status", "--porcelain"])?.is_empty() {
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
    let base = fetch(&root, &repo, from)?;
    if locked("TEMPLATE_COMMIT").is_some_and(|commit| commit != base) {
        return Err(format!(
            "{from} no longer names the commit {LOCK} holds: the template moved the tag"
        ));
    }
    let new = fetch(&root, &repo, tag)?;
    let (before, after) = (tree(&root, &base)?, tree(&root, &new)?);
    let homes = or("TEMPLATE_HOME", HOME);
    let labels = [
        "local".to_owned(),
        format!("template {from}"),
        format!("template {tag}"),
    ];
    let mut clean = true;
    for path in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        let text = path.to_string_lossy();
        // A case-insensitive disk would take another spelling for the same file.
        if text.eq_ignore_ascii_case(SETTINGS) || text.eq_ignore_ascii_case(LOCK) {
            continue;
        }
        let home = homes.split_whitespace().any(|home| path.starts_with(home));
        let dest = if home {
            path.clone()
        } else {
            Path::new(VENDOR).join(path)
        };
        let (old, next) = (before.get(path), after.get(path));
        // The vendored copy is kept whole, so a file it lacks is written even unchanged.
        if old == next && home {
            continue;
        }
        let found = local(&root, &dest)?;
        if old == next && !matches!(found, Local::Absent) {
            continue;
        }
        let read = |tracked: Option<&Tracked>| tracked.map(|t| entry(&root, t)).transpose();
        // A vendored file that is missing has no local change to keep.
        let base = match found {
            Local::Absent if !home => None,
            _ => read(old)?,
        };
        let labels = [&labels[0][..], &labels[1], &labels[2]];
        clean &= apply(&root, &dest, base, read(next)?, found, labels)?;
    }
    write_nofollow(
        &root.join(LOCK),
        format!("TEMPLATE_TAG={tag}\nTEMPLATE_COMMIT={new}\n").as_bytes(),
    )
    .map_err(|error| format!("{LOCK}: {error}"))?;
    let settings =
        |files: &BTreeMap<PathBuf, Tracked>| files.get(Path::new(SETTINGS)).map(|t| t.oid.clone());
    if settings(&before) != settings(&after) {
        let diff = ["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        let shown = git(&root, &[&diff[..], &[&base, &new, "--", SETTINGS]].concat())?;
        println!(
            "\n{SETTINGS} changed in the template and was not written; apply what you want by hand:\n{}",
            String::from_utf8_lossy(&shown)
        );
    }
    Ok(clean)
}
