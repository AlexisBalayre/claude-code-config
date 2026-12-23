use crate::added_lines::git_loud;
use crate::common::Config;
use crate::{ensure_deps, pinned};
use std::path::Path;
use std::process::{exit, Command};

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn status(command: &mut Command) -> Result<(), i32> {
    match command
        .status()
        .map_or(127, |status| status.code().unwrap_or(1))
    {
        0 => Ok(()),
        code => Err(code),
    }
}

/// Refuse a link at `.claude` of the worktree `tree`, or at a path under it that a launch writes,
/// reads or denies its worker. The trunk or a worker can have put one there, and the launch runs
/// outside any sandbox, so it would write through the link or read what it leads to.
pub(crate) fn refuse_links(tree: &Path) -> Result<(), String> {
    // Whole paths, never a trailing slash: that would follow a link.
    for entry in [
        ".claude",
        ".claude/bin",
        ".claude/bin/claude-hooks",
        ".claude/hooks",
        ".claude/settings.json",
        ".claude/settings.local.json",
        ".claude/project.env",
    ] {
        let at = tree.join(entry);
        match at.symlink_metadata() {
            Ok(found) if found.is_symlink() => {
                return Err(format!(
                    "{} is a link, which the launch does not follow",
                    at.display()
                ))
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{}: {error}", at.display()))
            }
            _ => {}
        }
    }
    Ok(())
}

/// Create `.worktrees/<name>` under the current directory on `<prefix>/<name>`, from origin's
/// trunk, with this checkout's hooks binary and no dependencies installed. Returns the branch;
/// Err holds the failed command's code.
pub(crate) fn create(config: &Config, name: &str) -> Result<String, i32> {
    // .claude/bin is ignored, so a new worktree has no binary, and every hook its session runs
    // calls it.
    let bin = ".claude/bin/claude-hooks";
    if !Path::new(bin).is_file() {
        eprintln!("Error: no {bin} to copy into the worktree; `bash setup.sh`, or the guards plugin's `claude-hooks-setup`, fetches it.");
        return Err(1);
    }
    let or_default = |key: &str, default: &str| {
        Some(config.get(key))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| default.into())
    };
    let dir = format!(".worktrees/{name}");
    let branch = format!("{}/{name}", or_default("WORKTREE_BRANCH_PREFIX", "feature"));

    // From origin's trunk, not the checkout's HEAD, which may be stale or on another branch. By its
    // full name: a bare origin/<trunk> resolves to a local branch or tag of that name first.
    // --no-track: a branch tracking the trunk would aim a bare `git push` at it.
    let trunk = or_default("GIT_TRUNK", "main");
    status(Command::new("git").args(["fetch", "--quiet", "origin", &trunk]))?;
    status(pinned::git().args([
        "worktree",
        "add",
        "--no-track",
        &dir,
        "-b",
        &branch,
        &format!("refs/remotes/origin/{trunk}"),
    ]))?;
    // Before the write below: the trunk's tree can hold a link there.
    if let Err(error) = refuse_links(Path::new(&dir)) {
        eprintln!("Error: {error}; the new worktree {dir} is left as it is");
        return Err(1);
    }
    let copy = Path::new(&dir).join(bin);
    if let Err(error) = std::fs::create_dir_all(Path::new(&dir).join(".claude/bin"))
        .and_then(|()| std::fs::copy(bin, &copy))
    {
        eprintln!("Error: copying {bin} into {dir}: {error}");
        return Err(1);
    }
    Ok(branch)
}

pub fn run(args: &[String]) {
    let root = git_loud(&["rev-parse", "--show-toplevel"]).unwrap_or_else(|code| exit(code));
    if std::env::set_current_dir(&root).is_err() {
        exit(1)
    }

    let Some(name) = args.first().filter(|name| !name.is_empty()) else {
        eprintln!("Usage: .claude/bin/claude-hooks worktree-create <name>");
        exit(1)
    };
    if !valid_name(name) {
        eprintln!(
            "Error: invalid worktree name '{name}' (letters, digits, . _ - only; no leading dash)."
        );
        exit(1)
    }
    let dir = format!(".worktrees/{name}");
    if Path::new(&dir).is_dir() {
        eprintln!("Error: Worktree '{dir}' already exists.");
        exit(1)
    }
    let config = Config::load(".");
    let branch = create(&config, name).unwrap_or_else(|code| exit(code));

    // Fresh worktrees start without installed dependencies; a lazy project's gates see to it.
    let install = config.get("INSTALL_CMD");
    if !install.is_empty() && !ensure_deps::lazy(&config) {
        status(
            Command::new("bash")
                .args(["-c", &install])
                .current_dir(&dir),
        )
        .unwrap_or_else(|code| exit(code));
    }

    println!();
    println!("Worktree created:");
    println!("  Directory: {dir}");
    println!("  Branch:    {branch}");
    println!();
    println!("cd {dir}");
}
