//! `claude-hooks init`: create the project files no plugin can hold, keeping every one that is
//! already there. `.claude/settings.json` is printed, not written: its change is the user's to
//! accept.

mod settings;

use crate::check_agent_config::{lists_paths, rule_drift, rules_drift};
use crate::common::git_command;
use crate::memory_lint::prose;
use crate::nofollow::{Dir, Kind};
use regex_lite::Regex;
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

/// Make sure `is_there` accepts the file at `path`, appending `line` when it does not.
/// A link is left alone: its target may be a file that must not hold the line.
fn add_line(path: &str, line: &str, is_there: Has) -> io::Result<&'static str> {
    let (dir, name) = parent(path)?;
    match dir.kind(name)? {
        None => report(dir.create(name, &format!("{line}\n"))),
        Some(Kind::File) => {
            let mut bytes = Vec::new();
            dir.open(name, libc::O_RDONLY)?.read_to_end(&mut bytes)?;
            if is_there(&String::from_utf8_lossy(&bytes)) {
                return Ok("kept");
            }
            let gap = match bytes.last() {
                None | Some(b'\n') => "",
                Some(_) => "\n",
            };
            let added = format!("{gap}{line}\n");
            if !is_there(&format!("{}{added}", String::from_utf8_lossy(&bytes))) {
                let why = "a line added at the end would not be read: \
                           close the open code fence or comment";
                return Err(io::Error::new(io::ErrorKind::InvalidData, why));
            }
            dir.open(name, libc::O_WRONLY | libc::O_APPEND)?
                .write_all(added.as_bytes())?;
            Ok("added a line to")
        }
        Some(_) => Ok("kept"),
    }
}

/// Link the area's rule to its doc, unless the doc lists no `paths:`, and say what is there.
/// `false` for a rule that `check-agent-config` refuses.
fn link_rule(area: &str) -> io::Result<bool> {
    let doc = format!("docs/conventions/{area}.md");
    let rule = rule_of(area);
    let done = if lists_paths(&String::from_utf8_lossy(&std::fs::read(&doc)?)) {
        parent(&rule)?;
        let made = std::os::unix::fs::symlink(format!("../../{doc}"), &rule);
        Some(report(made)?)
    } else {
        None
    };
    if let Some(drift) = rule_drift(area) {
        eprintln!("init: {drift}");
        return Ok(false);
    }
    match done {
        Some(done) => eprintln!("init: {done} {rule}"),
        None => eprintln!("init: no rule for {doc}: it lists no `paths:` block list"),
    }
    Ok(true)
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

/// Whether this text imports AGENTS.md: a word of its own, outside code and HTML comments.
fn imports(text: &str) -> bool {
    let lines: Vec<String> = prose(text).into_iter().map(|(_, line)| line).collect();
    let comment = Regex::new("(?s)<!--.*?(-->|$)").expect("a valid pattern");
    comment
        .replace_all(&lines.join("\n"), " ")
        .split_whitespace()
        .any(|word| matches!(word, "@AGENTS.md" | "@./AGENTS.md"))
}

fn names(text: &str, folder: &str) -> bool {
    text.lines()
        .any(|line| line.trim().trim_matches('/') == folder)
}

fn ignores_bin(text: &str) -> bool {
    names(text, ".claude/bin")
}

fn ignores_worktrees(text: &str) -> bool {
    names(text, ".worktrees")
}

/// Whether a file's text already holds what a line would add.
type Has = fn(&str) -> bool;

const IGNORED: [(&str, Has); 2] = [
    (".claude/bin/", ignores_bin),
    (".worktrees/", ignores_worktrees),
];

fn has_line(path: &str, is_there: Has) -> bool {
    std::fs::read(path).is_ok_and(|bytes| is_there(&String::from_utf8_lossy(&bytes)))
}

/// Why git reads no line of `.gitignore`, when something other than a plain file is there.
fn unread_ignore() -> Option<&'static str> {
    std::fs::symlink_metadata(".gitignore")
        .is_ok_and(|found| !found.is_file())
        .then_some(".gitignore is a link or not a file, which git does not read: make it a file")
}

fn links_to(path: &str, name: &str) -> bool {
    std::fs::read_link(path).is_ok_and(|to| to.ends_with(name))
}

/// Whether AGENTS.md has a table under its `## Conventions` heading.
fn has_table(text: &str) -> bool {
    text.lines()
        .skip_while(|line| line.trim_end() != "## Conventions")
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .any(|line| line.starts_with('|'))
}

fn settings_or_exit<T>(result: Result<T, String>) -> T {
    result.unwrap_or_else(|error| {
        eprintln!("init: {error}");
        exit(1)
    })
}

fn rule_of(area: &str) -> String {
    format!(".claude/rules/{area}-conventions.md")
}

/// The paths that must reach a commit.
fn committed() -> Vec<String> {
    let mut paths: Vec<String> = FILES.iter().map(|(path, _)| (*path).to_owned()).collect();
    paths.extend(["CLAUDE.md".to_owned(), settings::PATH.to_owned()]);
    let rules = AREAS.map(rule_of).into_iter();
    paths.extend(rules.filter(|rule| Path::new(rule).is_symlink()));
    paths
}

/// Name what a rerun or the user still has to add, and write nothing.
fn check() {
    let mut gaps = Vec::new();
    for (path, _) in FILES {
        if !Path::new(path).is_file() {
            gaps.push(format!("{path} is missing"));
        }
    }
    let linked = links_to("AGENTS.md", "CLAUDE.md") || links_to("CLAUDE.md", "AGENTS.md");
    if !linked && !has_line("CLAUDE.md", imports) {
        gaps.push("CLAUDE.md lacks the line @AGENTS.md".to_owned());
    }
    if std::fs::read_to_string("AGENTS.md").is_ok_and(|text| !has_table(&text)) {
        gaps.push("AGENTS.md has no table under ## Conventions".to_owned());
    }
    if let Some(why) = unread_ignore() {
        gaps.push(why.to_owned());
    } else {
        for (line, is_there) in IGNORED {
            if !has_line(".gitignore", is_there) {
                gaps.push(format!(".gitignore lacks the line {line}"));
            }
        }
    }
    gaps.extend(rules_drift());
    for rule in settings_or_exit(settings::missing_deny()) {
        gaps.push(format!("{} lacks the deny rule {rule}", settings::PATH));
    }
    for gap in &gaps {
        eprintln!("init: {gap}");
    }
    let committed = committed();
    refuse_ignored(&committed.iter().map(String::as_str).collect::<Vec<_>>());
    if !gaps.is_empty() {
        exit(1)
    }
    eprintln!("init: nothing is missing");
}

/// The lines only the user places, in a shell startup file and an uncommitted settings file.
/// They belong to the main checkout, so a linked worktree prints none.
fn print_own_lines() {
    let root = match std::env::current_dir() {
        Ok(root) if root.join(".git").is_dir() => root,
        _ => return,
    };
    let bin = root.join(".claude/bin/claude-hooks").display().to_string();
    let bin = bin.replace('\'', r"'\''");
    eprintln!("init: to start the lead and the workers, add to your shell's startup file:");
    for command in ["lead", "workers"] {
        eprintln!("  {command}() {{ '{bin}' {command} \"$@\"; }}");
    }
    let excluded: Has = |text| text.contains("**/.worktrees/**");
    if !has_line(".claude/settings.local.json", excluded) {
        eprintln!("init: to keep worktree CLAUDE.md files out of this checkout's context, add");
        eprintln!("init: to .claude/settings.local.json, never to a checked-in settings file:");
        eprintln!("  \"claudeMdExcludes\": [\"**/.worktrees/**\"]");
    }
}

fn print_settings(sandbox: bool) {
    let (text, kept) = settings_or_exit(settings::merged(sandbox));
    for value in kept {
        eprintln!("init: {}: kept {value}", settings::PATH);
    }
    let Some(text) = text else {
        return say(settings::PATH, Ok("kept"));
    };
    eprintln!(
        "init: {} lacks entries: write it as printed, never by a redirect onto it, \
         which empties it first",
        settings::PATH
    );
    print!("{text}");
}

pub fn run(args: &[String]) {
    let (sandbox, only_check) = match args {
        [] => (false, false),
        [flag] if flag == "--sandbox" => (true, false),
        [flag] if flag == "--check" => (false, true),
        _ => {
            eprintln!("init: usage: claude-hooks init [--sandbox | --check]");
            exit(2)
        }
    };
    if !Path::new(".git").exists() {
        eprintln!("init: run it from the root of a git repository");
        exit(1)
    }
    if only_check {
        return check();
    }
    for (path, text) in FILES {
        say(
            path,
            parent(path).and_then(|(dir, name)| report(dir.create(name, text))),
        );
    }
    // Something here will not work: the other steps still run, then init fails.
    let mut sound = true;
    // Where AGENTS.md links to CLAUDE.md, the import would make the file import itself.
    if links_to("AGENTS.md", "CLAUDE.md") {
        say("CLAUDE.md", Ok("kept"));
    } else {
        match add_line("CLAUDE.md", "@AGENTS.md", imports) {
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                eprintln!("init: CLAUDE.md: {error}");
                sound = false;
            }
            done => say("CLAUDE.md", done),
        }
    }
    if let Some(why) = unread_ignore() {
        eprintln!("init: {why}");
        sound = false;
    } else {
        for (line, is_there) in IGNORED {
            say(".gitignore", add_line(".gitignore", line, is_there));
        }
    }
    for area in AREAS {
        sound &= link_rule(area).unwrap_or_else(|error| {
            eprintln!("init: {}: {error}", rule_of(area));
            exit(1)
        });
    }
    let committed = committed();
    refuse_ignored(&committed.iter().map(String::as_str).collect::<Vec<_>>());
    print_settings(sandbox);
    print_own_lines();
    if !sound {
        exit(1)
    }
}
