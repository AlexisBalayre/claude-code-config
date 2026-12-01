use crate::common::anchor_here;
use regex_lite::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::exit;

const INDEX: &str = "MEMORY.md";
const MAX_LINES: usize = 200;
// Claude Code documents "25KB": the smaller reading never passes an index it would cut.
const MAX_BYTES: usize = 25_000;
const TYPES: [&str; 4] = ["user", "feedback", "project", "reference"];

fn cannot_run(message: &str) -> ! {
    eprintln!("claude-hooks memory-lint: {message}");
    exit(2)
}

/// Where Claude Code keeps the auto-memory of the main checkout above the current directory.
fn default_dir() -> Result<PathBuf, String> {
    let (main, _) = anchor_here()?.ok_or("no main checkout found from the current directory")?;
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let config = match var("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(var("HOME").ok_or("HOME is unset")?).join(".claude"),
    };
    let project: String = main
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    Ok(config.join("projects").join(project).join("memory"))
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path)
        .unwrap_or_else(|error| cannot_run(&format!("cannot read {}: {error}", path.display())))
}

/// The memory files at the top of `dir`, in byte order.
fn memory_files(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".md")
            && !name.starts_with('.')
            && name != INDEX
            && entry.path().is_file()
        {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// The lines of `text` with their numbers, fenced blocks left out and inline code spans cut:
/// a note that quotes `[[ -f x ]]` is not linking. A backtick later on a ``` line makes it
/// an inline span, not a fence.
fn prose(text: &str) -> Vec<(usize, String)> {
    let code = Regex::new("``.*?``|`[^`]*`").expect("a valid pattern");
    let mut fence = None;
    let mut out = Vec::new();
    for (at, line) in text.lines().enumerate() {
        let start = line.trim_start();
        let mark = start.chars().next().filter(|c| matches!(c, '`' | '~'));
        let after = mark.map_or(start, |mark| start.trim_start_matches(mark));
        let run = &start[..start.len() - after.len()];
        if let Some(open) = fence {
            if run.starts_with(open) && after.trim().is_empty() {
                fence = None;
            }
        } else if run.len() >= 3 && !(run.starts_with('`') && after.contains('`')) {
            fence = Some(run);
        } else {
            out.push((at + 1, code.replace_all(line, "").into_owned()));
        }
    }
    out
}

fn unquoted(value: &str) -> &str {
    value.trim().trim_matches(['"', '\''])
}

/// A bare link destination without the quoted title after it.
fn untitled(inside: &str) -> &str {
    let inside = inside.trim();
    let title = [" \"", " '"]
        .iter()
        .filter_map(|open| inside.find(open))
        .min();
    title.map_or(inside, |at| inside[..at].trim_end())
}

/// The frontmatter's `name`, and each thing wrong with the frontmatter at its line.
fn frontmatter(text: &str) -> (Option<String>, Vec<(usize, String)>) {
    let mut lines = text.lines().map(str::trim_end);
    if lines.next() != Some("---") {
        return (None, vec![(1, "no frontmatter: line 1 is not ---".into())]);
    }
    let block: Vec<&str> = lines.by_ref().take_while(|line| *line != "---").collect();
    // `take_while` eats the closing line, so only the count tells whether there was one.
    if text.lines().count() == block.len() + 1 {
        return (None, vec![(1, "frontmatter has no closing ---".into())]);
    }
    let mut fields = HashMap::new();
    let mut section = "";
    for (at, line) in block.into_iter().enumerate() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let nested = key.starts_with([' ', '\t']);
        if !nested {
            section = key;
        }
        let field = match (nested, key.trim()) {
            (false, "name") => "name",
            (false, "description") => "description",
            (true, "type") if section == "metadata" => "metadata.type",
            _ => continue,
        };
        fields.insert(field, (at + 2, unquoted(value)));
    }
    let mut wrong = Vec::new();
    for field in ["name", "description", "metadata.type"] {
        match fields.get(field) {
            None => wrong.push((1, format!("frontmatter has no {field}"))),
            Some((at, value)) if field == "metadata.type" && !TYPES.contains(value) => {
                wrong.push((
                    *at,
                    format!("{field} '{value}' is not one of {}", TYPES.join(", ")),
                ))
            }
            Some((at, "")) => wrong.push((*at, format!("{field} is empty"))),
            Some(_) => {}
        }
    }
    let name = fields.get("name").map(|(_, value)| value.to_string());
    (name.filter(|name| !name.is_empty()), wrong)
}

pub fn run(args: &[String]) {
    let dir = match args {
        [] => default_dir().unwrap_or_else(|error| {
            cannot_run(&format!("{error}; pass the memory directory as <dir>"))
        }),
        [dir] if !dir.starts_with('-') => PathBuf::from(dir),
        _ => cannot_run("usage: claude-hooks memory-lint [<dir>]"),
    };
    let files = memory_files(&dir).unwrap_or_else(|error| {
        cannot_run(&format!(
            "cannot read {}: {error}; pass the memory directory as <dir>",
            dir.display()
        ))
    });
    let texts: Vec<String> = files
        .iter()
        .map(|name| String::from_utf8_lossy(&read(&dir.join(name))).into_owned())
        .collect();
    let notes: Vec<_> = texts.iter().map(|text| frontmatter(text)).collect();
    let names: HashSet<&str> = notes
        .iter()
        .filter_map(|(name, _)| name.as_deref())
        .collect();
    let wiki = Regex::new(r"\[\[([^\[\]]+)\]\]").expect("a valid pattern");
    let unknown = |line: &str| -> Vec<String> {
        wiki.captures_iter(line)
            .map(|found| found[1].trim().to_string())
            .filter(|name| !names.contains(name.as_str()))
            .map(|name| format!("no memory file is named [[{name}]]"))
            .collect()
    };

    let mut failed = false;
    let mut report = |file: &str, mut problems: Vec<(usize, &str, String)>| {
        problems.sort_by_key(|problem| problem.0);
        for (line, level, message) in problems {
            failed |= level == "error";
            println!("{}:{line}: {level}: {message}", dir.join(file).display());
        }
    };

    let index = dir.join(INDEX);
    let mut listed = HashSet::new();
    let has_index = index.is_file();
    if has_index {
        let bytes = read(&index);
        let text = String::from_utf8_lossy(&bytes);
        let mut problems = Vec::new();
        let count = text.lines().count();
        if count > MAX_LINES {
            let message = format!("{count} lines: only the first {MAX_LINES} load");
            problems.push((MAX_LINES + 1, "error", message));
        }
        if bytes.len() > MAX_BYTES {
            let line = 1 + bytes[..MAX_BYTES].iter().filter(|b| **b == b'\n').count();
            let message = format!("{} bytes: only the first {MAX_BYTES} load", bytes.len());
            problems.push((line, "error", message));
        }
        // A `<>` target may hold the `)` that ends a bare one.
        let link = Regex::new(r"\]\((?:\s*<([^<>]*)>[^)]*|([^)]*))\)").expect("a valid pattern");
        for (at, line) in prose(&text) {
            for found in link.captures_iter(&line) {
                let target = match found.get(1) {
                    Some(bracketed) => bracketed.as_str(),
                    None => untitled(&found[2]),
                };
                if target.starts_with('#')
                    || target.starts_with("mailto:")
                    || target.contains("://")
                {
                    continue;
                }
                let mut file = target.split('#').next().unwrap_or(target);
                while let Some(rest) = file.strip_prefix("./") {
                    file = rest;
                }
                if !dir.join(file).is_file() {
                    problems.push((at, "error", format!("link to '{target}', which is no file")));
                } else if !listed.insert(file.to_string()) && files.iter().any(|f| f == file) {
                    problems.push((at, "error", format!("{file} is listed a second time")));
                }
            }
            problems.extend(unknown(&line).into_iter().map(|m| (at, "warning", m)));
        }
        report(INDEX, problems);
    } else if !files.is_empty() {
        let message = "the index is missing, so no memory file is listed".to_string();
        report(INDEX, vec![(1, "error", message)]);
    }

    for ((file, text), (_, wrong)) in files.iter().zip(&texts).zip(&notes) {
        let mut problems: Vec<_> = wrong
            .iter()
            .map(|(at, message)| (*at, "error", message.clone()))
            .collect();
        if has_index && !listed.contains(file) {
            problems.push((1, "error", format!("not listed in {INDEX}")));
        }
        for (at, line) in prose(text) {
            problems.extend(unknown(&line).into_iter().map(|m| (at, "warning", m)));
        }
        report(file, problems);
    }
    if failed {
        exit(1)
    }
}
