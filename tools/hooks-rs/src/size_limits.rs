//! The size limits of the files an agent loads, a part of `check-plugins`.
//!
//! The shipped list holds them, one `limit <bytes> <target>` a line: the target is `skill` (each
//! `SKILL.md`), `agent`, `description` (each description a model is shown) or a file's path from the
//! root, whose own limit replaces its kind's. A line `limits-for <owner>/<name> <id>` holds them to
//! that repository, so a copy of it, which keeps its own files, is not held to them. The id, which
//! CI knows as `GITHUB_REPOSITORY_ID`, tells a renamed repository from a copy: where only it or
//! only origin's name matches, the check fails.

use crate::added_lines::git_loud;
use crate::common::git;
use std::collections::{BTreeMap, BTreeSet};

/// Adds to `found` each file at `head` that passes its limit, and prints each limit line that
/// differs from `base`, so that a PR raising its own limit shows it.
pub fn check(
    head: &str,
    base_list: &str,
    head_list: &str,
    found: &mut Vec<String>,
) -> Result<(), i32> {
    // Lines and paths are the change's own text: escaped, none can start a CI log command.
    let (before, after) = (lines(base_list), lines(head_list));
    for line in before.difference(&after) {
        let line = line.escape_debug();
        eprintln!("check-plugins: note: the base's line `{line}` is gone");
    }
    for line in after.difference(&before) {
        let line = line.escape_debug();
        eprintln!("check-plugins: note: new line `{line}`");
    }

    let mut kinds: BTreeMap<&str, u64> = BTreeMap::new();
    let mut paths: BTreeMap<&str, u64> = BTreeMap::new();
    let mut repository = None;
    for &line in &after {
        match line.split_whitespace().collect::<Vec<_>>()[..] {
            ["limits-for", name, id] => {
                if repository.replace((name, id)).is_some() {
                    found.push("there is a second `limits-for` line".to_owned());
                }
            }
            ["limit", bytes, target] => match bytes.parse() {
                Ok(bytes) => {
                    let limits = match target {
                        "skill" | "agent" | "description" => &mut kinds,
                        _ => &mut paths,
                    };
                    if limits.insert(target, bytes).is_some() {
                        let target = target.escape_debug();
                        found.push(format!("there is a second limit line for {target}"));
                    }
                }
                Err(_) => found.push(format!(
                    "`{}`: {} is not a number of bytes",
                    line.escape_debug(),
                    bytes.escape_debug()
                )),
            },
            _ => found.push(format!(
                "`{}` is neither `limit <bytes> <target>` nor `limits-for <owner>/<name> <id>`",
                line.escape_debug()
            )),
        }
    }
    if kinds.is_empty() && paths.is_empty() {
        return Ok(());
    }
    if let Some((name, id)) = repository {
        let (named, same_id) = origin_and_id(name, id);
        let shown = name.escape_debug();
        if same_id.is_some_and(|same| same != named) {
            let id = id.escape_debug();
            found.push(format!(
                "`limits-for {shown} {id}`: origin and GITHUB_REPOSITORY_ID disagree on it, so \
                 write this repository's current name and id"
            ));
        }
        if !named && same_id != Some(true) {
            eprintln!("check-plugins: note: size limits skipped: origin is not {shown}");
            return Ok(());
        }
    }

    let listing = git_loud(&["ls-tree", "-r", "-l", "-z", "--full-tree", head])?;
    let mut sized = BTreeSet::new();
    for (meta, path) in listing.split('\0').filter_map(|e| e.split_once('\t')) {
        // <mode> <type> <sha> <size>, the size padded with spaces.
        let Some(size) = meta.split_whitespace().nth(3).and_then(|s| s.parse().ok()) else {
            continue;
        };
        let kind = kind(path);
        let limit = match paths.get(path) {
            Some(&limit) => {
                sized.insert(path);
                Some(limit)
            }
            None => kind.and_then(|kind| kinds.get(kind).copied()),
        };
        let shown_path = path.escape_debug().to_string();
        // A linked folder is one entry, which hides the files behind it from `kind`.
        if meta.starts_with("120000") && is_claude_folder(path) {
            found.push(format!(
                "{shown_path} is a link, which can hide files from their limits"
            ));
            continue;
        }
        // A link's size is its target's path.
        if limit.is_some() && meta.starts_with("120000") {
            found.push(format!(
                "{shown_path} is a link, which its limit cannot measure"
            ));
            continue;
        }
        if let Some(limit) = limit.filter(|&limit| size > limit) {
            found.push(too_long(&shown_path, size, limit));
        }
        if let (Some(_), Some(&limit)) = (kind, kinds.get("description")) {
            let text = git(".", &["show", &format!("{head}:{path}")]).unwrap_or_default();
            match description(&text) {
                Ok(Some(shown)) if shown.len() as u64 > limit => {
                    let what = format!("the description of {shown_path}");
                    found.push(too_long(&what, shown.len() as u64, limit));
                }
                Ok(_) => {}
                Err(problem) => found.push(format!("{shown_path}: {problem}")),
            }
        }
    }
    for path in paths.keys().filter(|path| !sized.contains(*path)) {
        let path = path.escape_debug();
        found.push(format!("a limit names {path}, which is no file"));
    }
    Ok(())
}

fn lines(list: &str) -> BTreeSet<&str> {
    list.lines()
        .map(str::trim)
        .filter(|line| line.starts_with("limit"))
        .collect()
}

fn too_long(what: &str, size: u64, limit: u64) -> String {
    format!(
        "{what} is {size} bytes, over its limit of {limit}: shorten it, or raise the limit and say \
         why in the PR"
    )
}

fn kind(path: &str) -> Option<&'static str> {
    match path.split('/').collect::<Vec<_>>()[..] {
        [".claude", "skills", _, "SKILL.md"] | ["plugins", _, "skills", _, "SKILL.md"] => {
            Some("skill")
        }
        [".claude", "agents", .., file] | ["plugins", _, "agents", file]
            if file.ends_with(".md") =>
        {
            Some("agent")
        }
        _ => None,
    }
}

/// Whether a link at `path` can stand for a folder of skills or agents. Under `plugins/`,
/// `check-plugins` itself refuses one.
fn is_claude_folder(path: &str) -> bool {
    match path.split('/').collect::<Vec<_>>()[..] {
        [".claude"] | [".claude", "skills"] | [".claude", "skills", _] => true,
        [".claude", "agents", ..] => !path.ends_with(".md"),
        _ => false,
    }
}

/// Whether the shipped list's `limits-for` line names this repository, by origin or by CI's id: a
/// copy or another marketplace, which keeps its own files, is not held to this one's rules.
pub fn is_home(list: &str) -> bool {
    list.lines().any(
        |line| match line.split_whitespace().collect::<Vec<_>>()[..] {
            ["limits-for", name, id] => {
                let (named, same_id) = origin_and_id(name, id);
                named || same_id == Some(true)
            }
            _ => false,
        },
    )
}

/// Whether origin names `<owner>/<name>`, and whether CI's repository id, when set, is `id`.
fn origin_and_id(name: &str, id: &str) -> (bool, Option<bool>) {
    let current = std::env::var("GITHUB_REPOSITORY_ID").unwrap_or_default();
    let same_id = (!current.is_empty()).then(|| current == id);
    (origin_is(name), same_id)
}

/// Whether origin's URL ends in this `<owner>/<name>`, which GitHub reads in any case.
fn origin_is(repository: &str) -> bool {
    let url = git(".", &["remote", "get-url", "origin"]).unwrap_or_default();
    let url = url.trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let mut parts = url.rsplit(['/', ':']);
    let (name, owner) = (parts.next(), parts.next());
    let slug = owner
        .zip(name)
        .map(|(owner, name)| format!("{owner}/{name}"));
    slug.is_some_and(|slug| slug.eq_ignore_ascii_case(repository))
}

/// The description the model is shown: none for one that only the user can invoke. It must be one
/// line, the only form whose size this reads.
fn description(text: &str) -> Result<Option<&str>, &'static str> {
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return Err("has no frontmatter to read a description from");
    }
    let front: Vec<&str> = lines.take_while(|line| *line != "---").collect();
    if front.contains(&"disable-model-invocation: true") {
        return Ok(None);
    }
    let mut from = front
        .iter()
        .skip_while(|line| !line.starts_with("description:"));
    let value = from
        .next()
        .map(|line| line["description:".len()..].trim())
        .unwrap_or_default();
    let goes_on = from
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| line.starts_with([' ', '\t']));
    // A quoted value left open goes on below, at any indent.
    let left_open =
        value.starts_with(['"', '\'']) && (value.len() < 2 || !value.ends_with(&value[..1]));
    if value.is_empty() || value.starts_with(['>', '|']) || goes_on || left_open {
        return Err("needs a description on one line");
    }
    Ok(Some(value))
}
