//! Export one commit's copy of the plugin into a new folder, for a trial load of a branch.

use crate::common::{anchor_here, main_pin, pin, Config};
use crate::pinned;
use crate::worker_permission::ascii;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

/// The plugin, and the file outside it that one of its links points at.
const PATHS: [&str; 2] = [
    "plugins/core",
    "plugins/review/skills/pr-ci-review/REVIEW.md",
];

pub fn run(args: &[String]) {
    if let Err(reason) = export(args) {
        eprintln!("claude-hooks plugin-export: {reason}");
        exit(1);
    }
}

fn export(args: &[String]) -> Result<(), String> {
    let [sha, dir] = args else {
        return Err("usage: claude-hooks plugin-export <sha> <dir>".into());
    };
    let (main, tree) = anchor_here()?.ok_or("run it from the main checkout")?;
    if tree.is_some() {
        return Err(format!(
            "a worker writes this worktree; run it from {}",
            main.display()
        ));
    }
    pin(main_pin(&main)?);
    let target = new_folder(Path::new(dir), &main)?;

    // A ref name would follow whatever its writer moves it to after the diff is read.
    let commit = format!("{sha}^{{commit}}");
    if pinned_out(&main, &["rev-parse", "--verify", "--quiet", &commit])
        .is_none_or(|found| found.trim_ascii_end() != sha.as_bytes())
    {
        return Err(format!("{sha} is not the full id of a commit here"));
    }

    let mut trunk = Config::load(&main).get("GIT_TRUNK");
    if trunk.is_empty() {
        trunk = "main".into();
    }
    let head = format!("refs/heads/{trunk}");
    // From origin itself: a worker can rewrite the local refs.
    let listed = pinned_out(&main, &["ls-remote", "origin", &head])
        .ok_or_else(|| format!("ls-remote origin {trunk} failed"))?;
    // The pattern matches by suffix, so only the exact name counts.
    let named = format!("\t{head}");
    let base = String::from_utf8_lossy(&listed)
        .lines()
        .find_map(|line| line.strip_suffix(&named))
        .map(str::to_owned)
        .ok_or_else(|| format!("origin has no branch {trunk}"))?;
    if pinned_out(&main, &["cat-file", "-e", &format!("{base}^{{commit}}")]).is_none() {
        return Err(format!(
            "origin's {trunk} is {base}, which is missing here: run git fetch origin {head}"
        ));
    }

    // git archive applies the attributes of the tree it archives, whatever --attr-source says:
    // export-subst writes commit text into a file, and a filter writes what its driver returns.
    // The whole tree, since a file above the exported paths reaches into them.
    let changed = pinned_out(
        &main,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            &base,
            sha,
        ],
    )
    .ok_or_else(|| format!("cannot compare {base} with {sha}"))?;
    let attributes: Vec<String> = changed
        .split(|&byte| byte == 0)
        .filter(|path| {
            let name = path.rsplit(|&byte| byte == b'/').next().unwrap_or(path);
            name.eq_ignore_ascii_case(b".gitattributes")
        })
        .map(shown)
        .collect();
    if !attributes.is_empty() {
        return Err(format!(
            "refused, since {sha} and origin's {trunk} differ in {}, which git archive would \
             apply. If the branch is only behind the trunk, merge the trunk into it",
            attributes.join(", ")
        ));
    }

    check_tree(&main, sha)?;

    let archive = pinned_out(
        &main,
        &[&["archive", sha.as_str()][..], &PATHS[..]].concat(),
    )
    .ok_or_else(|| format!("git archive of {sha} failed"))?;
    std::fs::create_dir_all(&target)
        .and_then(|()| unpack(&archive, &target))
        .map_err(|error| {
            format!(
                "cannot write {}: {error}; it may hold part of the export, so remove it before a rerun",
                target.display()
            )
        })?;

    println!(
        "exported {sha} to {target}\n\
         what it changes in {paths} since origin's {trunk}, {base}:",
        target = target.display(),
        paths = PATHS.join(" "),
    );
    show_diff(&main, &base, sha).ok_or_else(|| {
        format!(
            "cannot show the diff: do not load {} before you have read it",
            target.display()
        )
    })?;
    let plugin = format!("{}/{}", target.display(), PATHS[0]);
    println!(
        "once you have read it: claude --plugin-dir '{}'",
        plugin.replace('\'', r"'\''")
    );
    Ok(())
}

/// `bytes` as printable ASCII that no other bytes print as, since a terminal can hide or reorder
/// a line that holds anything else: a backslash doubled, each other character outside printable
/// ASCII as `\uXXXX`, and each byte that is not UTF-8 as `\xNN`.
pub fn shown(bytes: &[u8]) -> String {
    let mut shown = String::new();
    for chunk in bytes.utf8_chunks() {
        shown.push_str(&ascii(&chunk.valid().replace('\\', r"\\")));
        for byte in chunk.invalid() {
            shown.push_str(&format!("\\x{byte:02x}"));
        }
    }
    shown
}

/// Write `text` to `out` a line at a time, each as `shown` prints it.
pub fn print_lines(out: &mut impl Write, text: &[u8]) -> std::io::Result<()> {
    for line in text.split_inclusive(|&byte| byte == b'\n') {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        // Not println!, which panics once a pipe's reader has quit.
        writeln!(out, "{}", shown(line))?;
    }
    Ok(())
}

/// Print the stderr of a command, which can quote what the branch or an attributes file holds.
fn print_stderr(text: &[u8]) {
    // A stderr that takes no writes leaves nowhere to report that.
    let _ = print_lines(&mut std::io::stderr().lock(), text);
}

/// Print what `sha` changes in the exported paths since `base`, as the text of the files whatever
/// attributes or config say.
fn show_diff(main: &Path, base: &str, sha: &str) -> Option<()> {
    let args = [
        "diff",
        "--no-color",
        "--text",
        "--no-textconv",
        "--no-ext-diff",
        base,
        sha,
        "--",
    ];
    let diff = pinned_out(main, &[&args[..], &PATHS[..]].concat())?;
    print_lines(&mut std::io::stdout().lock(), &diff).ok()
}

/// Refuse the exported paths of `sha` unless the disk holds each entry where the diff names it,
/// and each link's target is leading `../` steps and then the plain path of a file there. Any
/// other link could reach a file that changes after the diff is read, through a link outside the
/// export too.
fn check_tree(main: &Path, sha: &str) -> Result<(), String> {
    let unread = || format!("cannot read the tree of {sha}");
    // With -t the folders are listed too, each before what it holds.
    let args = [&["ls-tree", "-r", "-t", "-z", sha, "--"][..], &PATHS[..]].concat();
    let listed = pinned_out(main, &args).ok_or_else(unread)?;
    let mut names = HashMap::new();
    let mut folders = HashSet::new();
    let mut files = HashSet::new();
    let mut links = Vec::new();
    // Each entry is `<mode> <type> <id>\t<path>`.
    for entry in listed.split(|&byte| byte == 0) {
        let Some(tab) = entry.iter().position(|&byte| byte == b'\t') else {
            continue;
        };
        let (head, path) = (&entry[..tab], &entry[tab + 1..]);
        if !written_as_named(path, &folders) {
            return Err(format!(
                "refused, since a disk could write {} elsewhere than it says: each part of a path \
                 must be printable ASCII, not empty, . or .., not ending in a dot or a space and \
                 free of \\ : * ? \" < > |, under a folder the tree lists",
                shown(path)
            ));
        }
        // macOS takes two names that differ only in case for one.
        if let Some(first) = names.insert(path.to_ascii_lowercase(), path) {
            return Err(format!(
                "refused, since {} and {} can be one name on disk",
                shown(first),
                shown(path)
            ));
        }
        if head.starts_with(b"040000 ") {
            folders.insert(path);
        } else if head.starts_with(b"100") {
            files.insert(path);
        } else if head.starts_with(b"120000 ") {
            let id = head.rsplit(|&byte| byte == b' ').next().unwrap_or(head);
            links.push((path, String::from_utf8_lossy(id).into_owned()));
        }
    }
    for (path, id) in links {
        let target = pinned_out(main, &["cat-file", "blob", &id]).ok_or_else(unread)?;
        if !resolve(path, &target).is_some_and(|found| files.contains(found.as_slice())) {
            return Err(format!(
                "refused, since the link {} points at {}, not by a relative path to a file the \
                 export holds",
                shown(path),
                shown(&target)
            ));
        }
    }
    Ok(())
}

/// Whether each part of `path` is a plain name of printable ASCII, which no disk folds into
/// another beyond its case, and `folders` holds the folder `path` is in.
fn written_as_named(path: &[u8], folders: &HashSet<&[u8]>) -> bool {
    let slash = |&byte: &u8| byte == b'/';
    // A name that holds a slash makes a folder on disk with no entry of its own.
    path.split(slash).all(plain_part)
        && path
            .iter()
            .rposition(slash)
            .is_none_or(|end| folders.contains(&path[..end]))
}

/// Whether `part`, one part of a path, is a plain name of printable ASCII, which no disk folds
/// into another beyond its case.
pub fn plain_part(part: &[u8]) -> bool {
    // FAT, NTFS and SMB drop a trailing dot or space and refuse these characters, so a name
    // with one can land under another.
    !matches!(part, b"" | b"." | b"..")
        && !matches!(part.last(), Some(b'.' | b' '))
        && part
            .iter()
            .all(|byte| (b' '..=b'~').contains(byte) && !b"\\:*?\"<>|".contains(byte))
}

/// The path `target` names from the link at `link`, when it is leading `../` steps that stay in
/// the tree and then plain names.
fn resolve(link: &[u8], target: &[u8]) -> Option<Vec<u8>> {
    let slash = |&byte: &u8| byte == b'/';
    let mut path: Vec<&[u8]> = link.split(slash).collect();
    path.pop();
    let mut names = target.split(slash).peekable();
    while names.next_if(|&name| name == b"..").is_some() {
        path.pop()?;
    }
    for name in names {
        if matches!(name, b"" | b"." | b"..") {
            return None;
        }
        path.push(name);
    }
    Some(path.join(&b'/'))
}

/// The path `dir` names, once it is a folder that is empty or still to make, outside the
/// checkout `main`, whose files a session can write. A session can write some folders outside
/// it too, such as its scratch ones, which pass: pick one no session can write, such as a new
/// folder directly in the user's home.
fn new_folder(dir: &Path, main: &Path) -> Result<PathBuf, String> {
    let shown = dir.display();
    let target = match dir.symlink_metadata() {
        Ok(_) => {
            if !std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none()) {
                return Err(format!("{shown} is not an empty folder"));
            }
            dir.canonicalize()
        }
        Err(_) => {
            let name = dir
                .file_name()
                .ok_or_else(|| format!("{shown} names no new folder"))?;
            let parent = dir
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            parent.canonicalize().map(|parent| parent.join(name))
        }
    }
    .map_err(|error| format!("{shown}: {error}"))?;
    let main = main.canonicalize().map_err(|error| error.to_string())?;
    if target.starts_with(&main) {
        return Err(format!("{shown} is inside the checkout {}", main.display()));
    }
    Ok(target)
}

/// The stdout of a git call in the main checkout, or None when it fails; its stderr is printed.
fn pinned_out(main: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = pinned::git().current_dir(main).args(args).output().ok()?;
    print_stderr(&out.stderr);
    out.status.success().then_some(out.stdout)
}

fn unpack(archive: &[u8], target: &Path) -> std::io::Result<()> {
    let mut tar = Command::new("tar")
        // Without -f, tar reads the archive TAPE names.
        .args(["-x", "-f", "-", "-C"])
        .arg(target)
        .env_remove("TAR_OPTIONS")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdin = tar.stdin.take();
    std::thread::scope(|scope| {
        // Beside the wait, which drains stderr: a tar blocked on that pipe stops reading.
        let writer = scope.spawn(|| stdin.map_or(Ok(()), |mut stdin| stdin.write_all(archive)));
        let out = tar.wait_with_output()?;
        print_stderr(&out.stderr);
        if !out.status.success() {
            return Err(std::io::Error::other("tar failed"));
        }
        writer
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}
