//! `claude-hooks init`: create the project files no plugin can hold, keeping every one that is
//! already there.

use crate::check_agent_config::lists_paths;
use crate::common::git_command;
use crate::nofollow::{Dir, Kind};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::exit;

const FILES: [(&str, &str); 4] = [
    (".claude/project.env", include_str!("init/project.env")),
    ("AGENTS.md", include_str!("init/agents-template.md")),
    (
        "docs/conventions/core.md",
        include_str!("init/core-template.md"),
    ),
    (
        "docs/conventions/testing.md",
        include_str!("init/testing-template.md"),
    ),
];
const AREAS: [&str; 2] = ["core", "testing"];

/// The folder that holds `path`, made when missing, and the name in it; no link is followed on
/// the way, so nothing is written outside the repository.
fn parent(path: &str) -> io::Result<(Dir, &str)> {
    let mut dir = Dir::root(".")?;
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    for folder in folders.split_terminator('/') {
        dir = dir
            .enter(folder, true)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    }
    Ok((dir, name))
}

fn report(made: io::Result<()>) -> io::Result<&'static str> {
    match made {
        Ok(()) => Ok("created"),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok("kept"),
        Err(error) => Err(error),
    }
}

/// Make sure the file at `path` has a line `is_there` accepts, appending `line` when none does.
/// A link is left alone: its target may be a file that must not hold the line.
fn add_line(path: &str, line: &str, is_there: fn(&str) -> bool) -> io::Result<&'static str> {
    let (dir, name) = parent(path)?;
    match dir.kind(name)? {
        None => report(dir.create(name, &format!("{line}\n"))),
        Some(Kind::File) => {
            let mut bytes = Vec::new();
            dir.open(name, libc::O_RDONLY)?.read_to_end(&mut bytes)?;
            if String::from_utf8_lossy(&bytes).lines().any(is_there) {
                return Ok("kept");
            }
            let gap = match bytes.last() {
                None | Some(b'\n') => "",
                Some(_) => "\n",
            };
            dir.open(name, libc::O_WRONLY | libc::O_APPEND)?
                .write_all(format!("{gap}{line}\n").as_bytes())?;
            Ok("added a line to")
        }
        Some(_) => Ok("kept"),
    }
}

/// Link the area's rule to its doc, unless the doc lists no `paths:`: `check-agent-config`
/// refuses a rule for such a doc.
fn link_rule(area: &str, rule: &str) -> io::Result<Option<&'static str>> {
    let doc = format!("docs/conventions/{area}.md");
    if !lists_paths(&String::from_utf8_lossy(&std::fs::read(&doc)?)) {
        return Ok(None);
    }
    parent(rule)?;
    report(std::os::unix::fs::symlink(format!("../../{doc}"), rule)).map(Some)
}

fn say(path: &str, done: io::Result<&str>) {
    match done {
        Ok(done) => eprintln!("init: {done} {path}"),
        Err(error) => {
            eprintln!("init: {path}: {error}");
            exit(1)
        }
    }
}

/// A file git ignores reaches no commit, clone or worktree, so the hooks there would run
/// without it.
fn refuse_ignored(paths: &[&str]) {
    let out = git_command()
        .args(["check-ignore", "--"])
        .args(paths)
        .output();
    let problem = match out {
        // Exit 1 is git's "none of them is ignored"; any other failure answers nothing.
        Ok(out) if out.status.code() == Some(1) => return,
        Ok(out) if out.status.success() => {
            let ignored = String::from_utf8_lossy(&out.stdout);
            let ignored = ignored.trim_end().replace('\n', ", ");
            format!("git ignores {ignored}: change the ignore rule so these can be committed")
        }
        Ok(out) => format!(
            "git check-ignore failed: {}",
            String::from_utf8_lossy(&out.stderr).trim_end()
        ),
        Err(error) => format!("cannot run git: {error}"),
    };
    eprintln!("init: {problem}");
    exit(1)
}

pub fn run(args: &[String]) {
    if !args.is_empty() {
        eprintln!("init: usage: claude-hooks init");
        exit(2)
    }
    if !Path::new(".git").exists() {
        eprintln!("init: run it from the root of a git repository");
        exit(1)
    }
    for (path, text) in FILES {
        say(
            path,
            parent(path).and_then(|(dir, name)| report(dir.create(name, text))),
        );
    }
    // Where AGENTS.md links to CLAUDE.md, the import would make the file import itself.
    if std::fs::read_link("AGENTS.md").is_ok_and(|to| to.ends_with("CLAUDE.md")) {
        say("CLAUDE.md", Ok("kept"));
    } else {
        let imports = |line: &str| line.trim() == "@AGENTS.md";
        say("CLAUDE.md", add_line("CLAUDE.md", "@AGENTS.md", imports));
    }
    let bin = |line: &str| line.trim().trim_matches('/') == ".claude/bin";
    say(".gitignore", add_line(".gitignore", ".claude/bin/", bin));
    let worktrees = |line: &str| line.trim().trim_matches('/') == ".worktrees";
    say(
        ".gitignore",
        add_line(".gitignore", ".worktrees/", worktrees),
    );
    let mut committed: Vec<String> = FILES.iter().map(|(path, _)| (*path).to_owned()).collect();
    committed.push("CLAUDE.md".to_owned());
    for area in AREAS {
        let rule = format!(".claude/rules/{area}-conventions.md");
        if let Some(done) = link_rule(area, &rule).transpose() {
            say(&rule, done);
            committed.push(rule);
        }
    }
    refuse_ignored(&committed.iter().map(String::as_str).collect::<Vec<_>>());
}
