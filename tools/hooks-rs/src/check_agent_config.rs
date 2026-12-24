use crate::added_lines::git_loud;
use crate::check_plugins;
use crate::common::pin_repository;
use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::Path;
use std::process::{exit, Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Spawns `cmd` with stdout and stderr merged into one unlinked temp file, as `>file 2>&1` does,
/// so a background process the command leaves behind cannot hold the reader open.
pub fn spawn_captured(cmd: &mut Command) -> std::io::Result<(Child, File)> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!(
        "claude-hooks.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    );
    let path = std::env::temp_dir().join(name);
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    let _ = fs::remove_file(&path);
    let child = cmd
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file.try_clone()?)
        .spawn()?;
    Ok((child, file))
}

pub fn captured_output(mut file: File) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = file.rewind().and_then(|()| file.read_to_end(&mut out));
    out
}

/// The entries of `dir` whose name ends in `suffix`, dot files aside, in byte order.
fn names_in(dir: &str, suffix: &str) -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(suffix) && !name.starts_with('.'))
        .collect();
    found.sort();
    found
}

/// Whether the frontmatter lists a path: a `- ` item between an opening `---` on line 1 and the
/// closing one.
pub fn lists_paths(doc: &str) -> bool {
    let mut lines = doc.lines();
    lines.next() == Some("---")
        && lines
            .take_while(|line| *line != "---")
            .filter_map(|line| line.trim_start().strip_prefix("- "))
            .any(|item| !item.trim_matches('"').is_empty())
}

/// What is wrong with the rule of the conventions doc for `area`, when something is. A doc with
/// `paths:` needs `.claude/rules/<area>-conventions.md` as a symlink to it: without one, Claude
/// Code never injects the doc.
pub fn rule_drift(area: &str) -> Option<String> {
    let doc = format!("docs/conventions/{area}.md");
    let rule = format!(".claude/rules/{area}-conventions.md");
    let target = format!("../../{doc}");
    if !fs::read(&doc).is_ok_and(|text| lists_paths(&String::from_utf8_lossy(&text))) {
        fs::symlink_metadata(&rule)
            .is_ok()
            .then(|| format!("{doc} has no paths:, so {rule} must not exist"))
    } else {
        (!fs::read_link(&rule).is_ok_and(|link| link == Path::new(&target)))
            .then(|| format!("{rule} must be a symlink to {target}"))
    }
}

/// How the conventions docs and their rules have drifted apart.
pub fn rules_drift() -> Vec<String> {
    let mut drift: Vec<String> = names_in("docs/conventions", ".md")
        .iter()
        .filter_map(|name| rule_drift(name.trim_end_matches(".md")))
        .collect();
    for name in names_in(".claude/rules", "-conventions.md") {
        let area = name.trim_end_matches("-conventions.md");
        let doc = format!("docs/conventions/{area}.md");
        if !Path::new(&doc).is_file() {
            drift.push(format!(".claude/rules/{name} names no {doc}"));
        }
    }
    drift
}

pub fn run(args: &[String]) {
    pin_repository("check-agent-config");
    let top = git_loud(&["rev-parse", "--show-toplevel"]).unwrap_or_else(|code| exit(code));
    if std::env::set_current_dir(&top).is_err() {
        exit(1);
    }
    let (Some(base), Some(head)) = (
        args.first().filter(|a| !a.is_empty()),
        args.get(1).filter(|a| !a.is_empty()),
    ) else {
        eprintln!("check-agent-config: usage: claude-hooks check-agent-config <base> <head>");
        exit(1);
    };
    let diff = git_loud(&["diff", "--name-only", "--no-renames", base, head])
        .unwrap_or_else(|code| exit(code));
    let mut failures = 0;

    for file in diff.lines() {
        if file.ends_with(".sh")
            && Path::new(file).is_file()
            && !Command::new("bash")
                .args(["-n", file])
                .status()
                .is_ok_and(|status| status.success())
        {
            eprintln!("check-agent-config: bash -n failed on {file}");
            failures += 1;
        }
    }

    // On every run, whatever the range: it costs two directory reads.
    for drift in rules_drift() {
        eprintln!("check-agent-config: {drift}");
        failures += 1;
    }
    for problem in check_plugins::problems(base, head).unwrap_or_else(|code| exit(code)) {
        eprintln!("check-agent-config: {problem}");
        failures += 1;
    }

    if failures > 0 {
        eprintln!("check-agent-config: {failures} failure(s)");
        exit(1);
    }
}
