//! Read Claude Code's local transcripts. What they hold is private: a caller prints counts and
//! the labels `label` cleans, never a value read from a record as it stands.

use crate::common::{anchor_here, claude_dir, project_slug};
use serde_json::Value;
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// The transcripts under `dir`, else those of this repository's main checkout and its worktrees.
pub fn files(dir: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let roots = match dir {
        Some(dir) => vec![dir.to_path_buf()],
        None => repository_dirs()?,
    };
    let mut files = Vec::new();
    for root in roots {
        walk(&root, &mut files)
            .map_err(|error| format!("cannot read {}: {error}", root.display()))?;
    }
    files.sort();
    Ok(files)
}

fn repository_dirs() -> Result<Vec<PathBuf>, String> {
    let (main, _) = anchor_here()?.ok_or("no main checkout found from the current directory")?;
    let own = project_slug(&main);
    let worktrees = format!("{}-", project_slug(&main.join(".worktrees")));
    let projects = claude_dir().join("projects");
    let entries = std::fs::read_dir(&projects)
        .map_err(|error| format!("cannot read {}: {error}", projects.display()))?;
    Ok(entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name == own || name.starts_with(&worktrees)
        })
        .map(|entry| entry.path())
        .collect())
}

// A link is not followed: it could lead to another project's transcripts.
fn walk(dir: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            walk(&path, files)?;
        } else if kind.is_file() && path.extension().is_some_and(|end| end == "jsonl") {
            files.push(path);
        }
    }
    Ok(())
}

/// The records of one transcript. A line that is not JSON, such as the one a live session is
/// still writing, is left out.
pub fn records(path: &Path) -> impl Iterator<Item = Value> {
    std::fs::File::open(path)
        .into_iter()
        .flat_map(|file| std::io::BufReader::new(file).split(b'\n'))
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_slice(&line).ok())
}

/// A session id, model or branch as it may be printed: anything else it holds is replaced.
pub fn label(text: &str) -> String {
    text.chars()
        .take(80)
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() || "._/-".contains(c) => c,
            _ => '?',
        })
        .collect()
}

/// The session a record belongs to, else the file's own name.
pub fn session(record: &Value, path: &Path) -> String {
    label(
        record["sessionId"]
            .as_str()
            .or_else(|| path.file_stem()?.to_str())
            .unwrap_or("unknown"),
    )
}
