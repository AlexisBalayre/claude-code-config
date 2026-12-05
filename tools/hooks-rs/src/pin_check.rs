use crate::common::project_dir;
use std::path::Path;

/// A one-line file's text, or None when it is missing, unreadable, empty, spans lines or holds a
/// control character.
fn one_line(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let line = text.trim_end_matches('\n');
    (!line.is_empty() && !line.chars().any(char::is_control)).then(|| line.to_owned())
}

/// What is wrong with the installed binary against the pin at `pin`, or None when they agree.
fn problem(pin: &Path, project: &Path) -> Option<String> {
    let Some(wanted) = one_line(pin) else {
        return Some(format!("{} is not a one-line release tag", pin.display()));
    };
    let bin = project.join(".claude/bin");
    if !bin.join("claude-hooks").is_file() {
        return Some(format!(
            "no .claude/bin/claude-hooks, and the plugin pins {wanted}"
        ));
    }
    match one_line(&bin.join("claude-hooks.tag")) {
        None => Some(format!(
            "the installed binary has no readable tag, and the plugin pins {wanted}"
        )),
        Some(have) if have != wanted => Some(format!(
            "the installed binary is {have}, and the plugin pins {wanted}"
        )),
        Some(_) => None,
    }
}

/// `pin-check <PIN file>`: warn on stderr when `.claude/bin/claude-hooks.tag` differs from the
/// pin, or either is missing. Exit 1 on a problem, 0 when in step, 2 for a missing argument; as a
/// `SessionStart` hook exit 1 shows the warning and does not block.
pub fn run(args: &[String]) {
    let [pin] = args else {
        eprintln!("usage: claude-hooks pin-check <PIN file>");
        std::process::exit(2)
    };
    if let Some(problem) = problem(Path::new(pin), Path::new(&project_dir())) {
        eprintln!("pin-check: {problem}: run the plugin's scripts/claude-hooks-setup");
        std::process::exit(1)
    }
}
