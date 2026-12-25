//! `claude-hooks init`: create the project files no plugin can hold, keeping every one that is
//! already there. `.claude/settings.json` is printed, not written: its change is the user's to
//! accept.

mod settings;

use crate::check_agent_config::{lists_paths, rule_drift, rules_drift};
use crate::common::{git_command, same_place};
use crate::nofollow::{Dir, Kind};
use std::ffi::OsStr;
use std::fs::Permissions;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::process::exit;
use std::sync::OnceLock;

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
const PROFILE: &str = FILES[0].0;
const AREAS: [&str; 2] = ["core", "testing"];

/// Why what is at `path` will not serve as the file it names; None for a file, a link a clone
/// is sure to follow (see `unreached`; never at `PROFILE` or the
/// settings file), or nothing at all in a place a clone gets (see `outside`).
fn unfit(path: &str) -> Option<String> {
    // Before the look at the file: a missing one is no better there.
    if let Some(why) = outside(Path::new(path)) {
        return Some(format!("{path} {why}"));
    }
    let found = match std::fs::symlink_metadata(path) {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => return Some(format!("{path}: {error}")),
    };
    let link = found.is_symlink();
    let why = if link && [PROFILE, settings::PATH].contains(&path) {
        "is a link, which the worker launch refuses: make it a file"
    } else if std::fs::read_link(path).is_ok_and(|to| to.is_absolute()) {
        "is an absolute link, which gives a clone or worktree no file of its own: make it \
         relative"
    } else {
        match (
            Path::new(path).canonicalize(),
            Path::new(".").canonicalize(),
        ) {
            (Ok(at), Ok(root)) if !at.starts_with(&root) => {
                "leads out of the repository, so a clone lacks it"
            }
            // Asked of `path`: macOS resolves `file/`, which opens nothing, to the file.
            (Ok(at), Ok(root)) if Path::new(path).is_file() => match std::fs::read_link(path) {
                Ok(to) => unreached(Path::new(path), &to, &at, &root)?,
                Err(_) => return None,
            },
            (Ok(_), Ok(_)) => "is not a file",
            _ => "is a link to nothing",
        }
    };
    Some(format!("{path} {why}"))
}

/// Why the link at `path`, which leads to `at` in the repository at `root`, may still give a
/// clone or new worktree no file. Only a link straight to its file is sure to: following other
/// links here would be to resolve paths as git and each system do.
fn unreached(path: &Path, to: &Path, at: &Path, root: &Path) -> Option<&'static str> {
    let folder = path.parent().unwrap_or(Path::new(""));
    // A link in the target leads `canonicalize` elsewhere.
    let straight = joined(folder, to).filter(|target| root.join(target) == at);
    let Some(target) = straight else {
        return Some(
            "does not point straight at its file, so a clone may lack it: link straight to \
             the file",
        );
    };
    outside(&target)
}

/// The folders the index holds as submodules: another repository even where no checkout has
/// given one a `.git`.
fn gitlinks() -> &'static [PathBuf] {
    static FOUND: OnceLock<Vec<PathBuf>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let out = git_command().args(["ls-files", "--stage", "-z"]).output();
        // A git that fails is left to `check-ignore` to report.
        let listed = match out {
            Ok(out) if out.status.success() => out.stdout,
            _ => Vec::new(),
        };
        listed
            .split(|&byte| byte == 0)
            .filter_map(|entry| {
                let entry = entry.strip_prefix(b"160000 ")?;
                let tab = entry.iter().position(|&byte| byte == b'\t')?;
                Some(PathBuf::from(OsStr::from_bytes(&entry[tab + 1..])))
            })
            .collect()
    })
}

/// Why a clone gets no file at `path`, read from the repository root, which is never asked
/// itself. A missing folder answers nothing, unless the index holds it as a submodule.
fn outside(path: &Path) -> Option<&'static str> {
    if path.iter().any(|part| part.eq_ignore_ascii_case(".git")) {
        return Some("leads into .git, which no clone gets");
    }
    let mut folder = PathBuf::new();
    // From the root down, so a linked folder is named before anything is looked up through it.
    for part in path.parent()? {
        folder.push(part);
        if folder.is_symlink() {
            return Some("is behind a linked folder, which init does not follow: make it a folder");
        }
        if folder.join(".git").exists() || gitlinks().contains(&folder) {
            return Some(
                "leads into another repository, such as a submodule, which a new worktree \
                 leaves empty",
            );
        }
    }
    None
}

/// Why a clone gets no rule for `area`, where `init` would link one: a missing doc is about to
/// be written with `paths:`.
fn unfit_rule(area: &str) -> Option<String> {
    let doc = std::fs::read(format!("docs/conventions/{area}.md"));
    if doc.is_ok_and(|text| !lists_paths(&String::from_utf8_lossy(&text))) {
        return None;
    }
    let rule = rule_of(area);
    outside(Path::new(&rule)).map(|why| format!("{rule} {why}"))
}

/// `to` as read from `folder`, when its only `..` come first and stay in the repository: one
/// further on would depend on what the folder before it is.
fn joined(folder: &Path, to: &Path) -> Option<PathBuf> {
    let mut at = folder.to_path_buf();
    let mut down = false;
    for part in to.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if !down && at.pop() => {}
            Component::Normal(name) => {
                down = true;
                at.push(name);
            }
            _ => return None,
        }
    }
    Some(at)
}

/// As `unfit`, for CLAUDE.md, whose import is sure to be read through a link only when the link
/// leads to AGENTS.md.
fn unfit_import() -> Option<String> {
    // The one chain that is kept: a link to AGENTS.md, itself a link that serves.
    // Compared as text: `Path` equality would take `AGENTS.md/`, which opens nothing.
    let chained = std::fs::read_link("CLAUDE.md").is_ok_and(|to| {
        ["AGENTS.md", "./AGENTS.md"]
            .iter()
            .any(|name| to.as_os_str() == *name)
    });
    if chained && Path::new("AGENTS.md").is_file() && unfit("AGENTS.md").is_none() {
        return None;
    }
    unfit("CLAUDE.md").or_else(|| {
        let elsewhere = Path::new("CLAUDE.md").is_symlink() && !imports_itself();
        elsewhere.then(|| "CLAUDE.md links to a file other than AGENTS.md: make it a file".into())
    })
}

/// Whether CLAUDE.md and AGENTS.md are one file, which needs no import.
fn imports_itself() -> bool {
    same_place(Path::new("CLAUDE.md"), Path::new("AGENTS.md"))
}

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
            dir.open(name, libc::O_WRONLY | libc::O_APPEND)?
                .write_all(format!("{gap}{line}\n").as_bytes())?;
            Ok("added a line to")
        }
        Some(_) => Ok("kept"),
    }
}

/// Make sure CLAUDE.md imports AGENTS.md, adding the line at the top of its body, where nothing
/// before it can hide it. A link is left alone, as in `add_line`.
fn add_import() -> io::Result<&'static str> {
    let (dir, name) = parent("CLAUDE.md")?;
    match dir.kind(name)? {
        None => report(dir.create(name, "@AGENTS.md\n")),
        Some(Kind::File) => {
            let mut file = dir.open(name, libc::O_RDONLY)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            if imports(&String::from_utf8_lossy(&bytes)) {
                return Ok("kept");
            }
            let (head, tail) = bytes.split_at(body_start(&bytes));
            // A frontmatter block that ends the file may lack its newline.
            let before: &[u8] = if head.len() > 3 && !head.ends_with(b"\n") {
                b"\n"
            } else {
                b""
            };
            let blank = tail.is_empty() || tail.starts_with(b"\n") || tail.starts_with(b"\r\n");
            let after: &[u8] = if blank { b"" } else { b"\n" };
            let new = [head, before, b"@AGENTS.md\n", after, tail].concat();
            // A rename would replace a file its owner made read-only.
            dir.open(name, libc::O_WRONLY)?;
            replace(&dir, name, &new, file.metadata()?.permissions())?;
            Ok("added a line to")
        }
        Some(_) => Ok("kept"),
    }
}

/// Write `bytes` over the file at `name` in one step: a new file, renamed onto it.
fn replace(dir: &Dir, name: &str, bytes: &[u8], mode: Permissions) -> io::Result<()> {
    let temp = format!(".{name}.init-{}", std::process::id());
    let mut file = dir.create_private(&temp)?;
    let done = file
        .write_all(bytes)
        .and_then(|()| file.set_permissions(mode))
        .and_then(|()| dir.rename(&temp, name));
    if done.is_err() {
        // The write's own error is the one to report.
        let _ = dir.remove(&temp);
    }
    done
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
    // Every file may already be named, and git fails on no path at all.
    if paths.is_empty() {
        return;
    }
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

/// The offset of CLAUDE.md's body: past a byte order mark and a closed frontmatter block.
fn body_start(bytes: &[u8]) -> usize {
    let mark = if bytes.starts_with(b"\xef\xbb\xbf") {
        3
    } else {
        0
    };
    let mut lines = bytes[mark..].split_inclusive(|&byte| byte == b'\n');
    let dashes = |line: &[u8]| line.trim_ascii_end() == b"---";
    let Some(first) = lines.next().filter(|line| dashes(line)) else {
        return mark;
    };
    let mut at = mark + first.len();
    for line in lines {
        at += line.len();
        if dashes(line) {
            return at;
        }
    }
    mark
}

/// Whether CLAUDE.md is sure to import AGENTS.md: a wrong "no" adds a second line, which is
/// harmless, and a wrong "yes" leaves AGENTS.md unread. Markdown is not parsed: the reading
/// stops at the first line that could open code, HTML or a link, and trusts only plain prose
/// and plain list items above it, which are taken to be imported.
fn imports(text: &str) -> bool {
    let body = &text[body_start(text.as_bytes())..];
    // A body that starts with `---` holds a frontmatter block that nothing closes.
    !body.starts_with("---")
        && body
            .lines()
            // `lines` takes the `\r` of a CRLF, so one left here ends a line in Markdown.
            .take_while(|line| !line.contains(['`', '<', '[', '\r']) && !line.contains("~~~"))
            .filter(|line| {
                line.starts_with(|first: char| first.is_ascii_alphabetic())
                    || ["@", "- @", "* @"]
                        .iter()
                        .any(|start| line.starts_with(start))
            })
            .flat_map(str::split_ascii_whitespace)
            .any(|word| matches!(word, "@AGENTS.md" | "@./AGENTS.md"))
}

fn names(text: &str, folder: &str) -> bool {
    text.lines()
        // Git drops trailing spaces and keeps leading ones.
        .any(|line| line.trim_end_matches(' ').trim_matches('/') == folder)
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

/// Why the path `line` names is not sure to be ignored, though `.gitignore` holds the line.
fn not_ignored(line: &str) -> Option<String> {
    let out = git_command()
        .args(["check-ignore", "-q", "--no-index", "--", line])
        .output();
    // Only exit 0 says "ignored": git answers nothing for a path through a link, among others.
    let why = match out {
        Ok(out) if out.status.success() => return None,
        Ok(out) if out.status.code() == Some(1) => {
            return Some(format!(
                "git does not ignore {line}: a later `!` line or another ignore file undoes it"
            ))
        }
        Ok(out) => String::from_utf8_lossy(&out.stderr).trim_end().to_owned(),
        Err(error) => format!("cannot run git: {error}"),
    };
    Some(format!("git cannot say whether it ignores {line}: {why}"))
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
    // A file already named as one that will not work is not asked about: for one in a
    // submodule, git only fails.
    let mut paths: Vec<String> = FILES
        .iter()
        .map(|(path, _)| *path)
        .chain([settings::PATH])
        .filter(|path| unfit(path).is_none())
        .map(str::to_owned)
        .collect();
    if unfit_import().is_none() {
        paths.push("CLAUDE.md".to_owned());
    }
    // A link reaches a clone without its file when git ignores the file. A link kept so far
    // points straight at it.
    let targets: Vec<String> = paths
        .iter()
        .filter_map(|path| {
            let to = std::fs::read_link(path).ok()?;
            Some(joined(Path::new(path).parent()?, &to)?.to_str()?.to_owned())
        })
        .collect();
    paths.extend(targets);
    let rules = AREAS.map(rule_of).into_iter();
    // Git only fails for one that a clone does not get.
    paths.extend(rules.filter(|rule| {
        let rule = Path::new(rule);
        rule.is_symlink() && outside(rule).is_none()
    }));
    paths
}

/// Name what a rerun or the user still has to add, and write nothing.
fn check() {
    let mut gaps = Vec::new();
    for (path, _) in FILES {
        if let Some(why) = unfit(path) {
            gaps.push(why);
        } else if !Path::new(path).is_file() {
            gaps.push(format!("{path} is missing"));
        }
    }
    gaps.extend(unfit(settings::PATH));
    if let Some(why) = unfit_import() {
        gaps.push(why);
    } else if !imports_itself() && !has_line("CLAUDE.md", imports) {
        let gap = "CLAUDE.md has no @AGENTS.md import that init can be sure is read";
        gaps.push(gap.to_owned());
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
            } else if let Some(why) = not_ignored(line) {
                gaps.push(why);
            }
        }
    }
    let rules: Vec<String> = AREAS.into_iter().filter_map(unfit_rule).collect();
    // One line for each rule.
    let drift = rules_drift().into_iter().filter(|drift| {
        let named = drift.split(' ').next();
        !rules.iter().any(|why| why.split(' ').next() == named)
    });
    gaps.extend(drift);
    gaps.extend(rules);
    match settings::missing_deny() {
        Ok(lacking) => gaps.extend(
            lacking
                .iter()
                .map(|rule| format!("{} lacks the deny rule {rule}", settings::PATH)),
        ),
        Err(error) => gaps.push(error),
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
    // All of them, before anything is written.
    let read = FILES.iter().map(|(path, _)| *path).chain([settings::PATH]);
    let rules = AREAS.into_iter().filter_map(unfit_rule);
    let bad: Vec<String> = read.filter_map(unfit).chain(rules).collect();
    if !bad.is_empty() {
        for why in bad {
            eprintln!("init: {why}");
        }
        exit(1)
    }
    for (path, text) in FILES {
        say(
            path,
            parent(path).and_then(|(dir, name)| report(dir.create(name, text))),
        );
    }
    // Something here will not work: the other steps still run, then init fails.
    let mut sound = true;
    // Where the two are one file, the import would make it import itself.
    if let Some(why) = unfit_import() {
        eprintln!("init: {why}");
        sound = false;
    } else if imports_itself() {
        say("CLAUDE.md", Ok("kept"));
    } else {
        say("CLAUDE.md", add_import());
    }
    if let Some(why) = unread_ignore() {
        eprintln!("init: {why}");
        sound = false;
    } else {
        for (line, is_there) in IGNORED {
            let done = add_line(".gitignore", line, is_there);
            let why = done.as_ref().ok().and_then(|_| not_ignored(line));
            // A line that does not work is not reported as kept.
            if why.is_none() || !matches!(done, Ok("kept")) {
                say(".gitignore", done);
            }
            if let Some(why) = why {
                eprintln!("init: {why}");
                sound = false;
            }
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
