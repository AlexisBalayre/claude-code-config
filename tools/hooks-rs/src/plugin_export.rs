//! Export one commit's copy of the plugin into a new folder, for a trial load of a branch.

use crate::common::{anchor_here, main_pin, pin, Config};
use crate::pinned;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

/// The plugin, and the file outside it that one of its links points at.
const PATHS: [&str; 2] = ["plugins/core", ".claude/skills/pr-ci-review/REVIEW.md"];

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
    if git(&main, &["rev-parse", "--verify", "--quiet", &commit])
        .is_none_or(|found| found.trim_ascii_end() != sha.as_bytes())
    {
        return Err(format!("{sha} is not the full id of a commit here"));
    }

    let trunk = Some(Config::load(&main).get("GIT_TRUNK"))
        .filter(|trunk| !trunk.is_empty())
        .unwrap_or_else(|| "main".into());
    let head = format!("refs/heads/{trunk}");
    // From origin itself: a worker can rewrite the local refs.
    let listed = git(&main, &["ls-remote", "origin", &head])
        .ok_or_else(|| format!("ls-remote origin {trunk} failed"))?;
    // The pattern matches by suffix, so only the exact name counts.
    let base = String::from_utf8_lossy(&listed)
        .lines()
        .find_map(|line| Some(line.split_once('\t').filter(|(_, name)| *name == head)?.0))
        .map(str::to_owned)
        .ok_or_else(|| format!("origin has no branch {trunk}"))?;
    if git(&main, &["cat-file", "-e", &format!("{base}^{{commit}}")]).is_none() {
        return Err(format!(
            "origin's {trunk} is {base}, which is missing here: run git fetch origin {head}"
        ));
    }

    // git archive applies the attributes of the tree it archives, whatever --attr-source says:
    // export-subst writes commit text into a file, and a filter writes what its driver returns.
    // The whole tree, since a file above the exported paths reaches into them.
    let changed = git(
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
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    if !attributes.is_empty() {
        return Err(format!(
            "refused, since {sha} and origin's {trunk} differ in {}, which git archive would \
             apply. If the branch is only behind the trunk, merge the trunk into it",
            attributes.join(", ")
        ));
    }

    let archive = git(
        &main,
        &[&["archive", sha.as_str()][..], &PATHS[..]].concat(),
    )
    .ok_or_else(|| format!("git archive of {sha} failed"))?;
    std::fs::create_dir_all(&target)
        .and_then(|()| unpack(&archive, &target))
        .map_err(|error| format!("cannot write {}: {error}", target.display()))?;

    println!(
        "exported {sha} to {target}\n\
         read what it changes before you load it:\n  \
         test ! -e .git/commondir && GIT_NO_REPLACE_OBJECTS=1 git diff {base} {sha} -- {paths}\n\
         then: claude --plugin-dir {target}/{plugin}",
        target = target.display(),
        paths = PATHS.join(" "),
        plugin = PATHS[0],
    );
    Ok(())
}

/// The path `dir` names, once it is a folder that is empty or still to make, outside the
/// checkout `main`, whose files a session can write.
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

/// The stdout of a git call in the main checkout, or None when it fails, its stderr shown.
fn git(main: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = pinned::git()
        .current_dir(main)
        .args(args)
        .stderr(Stdio::inherit())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

fn unpack(archive: &[u8], target: &Path) -> std::io::Result<()> {
    let mut tar = Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(target)
        .stdin(Stdio::piped())
        .spawn()?;
    let written = tar
        .stdin
        .take()
        .map_or(Ok(()), |mut stdin| stdin.write_all(archive));
    if !tar.wait()?.success() {
        return Err(std::io::Error::other("tar failed"));
    }
    written
}
