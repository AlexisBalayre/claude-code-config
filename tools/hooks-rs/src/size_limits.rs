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
        let shown_path = path.escape_debug().to_string();
        // A linked folder or a submodule is one entry, which hides the files behind it from
        // `kind`. A submodule is a folder whatever its name.
        let link = meta.starts_with("120000");
        let submodule = meta.starts_with("160000");
        if (link || submodule) && is_claude_folder(path)
            || submodule && path.starts_with(".claude/agents/")
        {
            found.push(format!(
                "{shown_path} is a link or a submodule, which can hide files from their limits"
            ));
            continue;
        }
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
        // A link's size is its target's path.
        if limit.is_some() && link {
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
            match description(&text, kind == Some("skill")) {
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

/// Whether a link or submodule at `path` can stand for a folder of skills or agents. Under
/// `plugins/`, `check-plugins` itself refuses one.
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

/// The description the model is shown: none for a skill that only the user can invoke. This reads
/// no YAML: it refuses a line holding `---` or a lone `\r`, and any other that is not blank, a
/// whole `key: value` or a line starting with `#`.
fn description(text: &str, skill: bool) -> Result<Option<&str>, String> {
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return Err("has no frontmatter to read a description from".to_owned());
    }
    let mut keys = BTreeMap::new();
    // `git` drops the last `\n`, so a CRLF file's closing line may keep its `\r`.
    for line in lines.take_while(|line| line.trim_end_matches('\r') != "---") {
        // Claude Code may close the block at any `---`, and YAML ends a line at a lone `\r`.
        let split = line.contains("---") || line.contains('\r');
        if !split && (line.trim().is_empty() || line.starts_with('#')) {
            continue;
        }
        let pair = line.split_once(": ").filter(|(key, value)| {
            let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
            !split && !key.is_empty() && key.chars().all(plain) && one_line(value.trim())
        });
        let Some((key, value)) = pair else {
            return Err(format!(
                "frontmatter line `{}` is not a `key: value` of its own: start the value with a \
                 letter or digit, or quote it whole on that line, with no inner quote, `\\` or \
                 comment after it, and write no `---` or carriage return",
                line.escape_debug()
            ));
        };
        if keys.insert(key, value).is_some() {
            return Err(format!("has a second `{key}` line"));
        }
    }
    if skill && keys.get("disable-model-invocation") == Some(&"true") {
        return Ok(None);
    }
    if skill && keys.contains_key("when_to_use") {
        return Err(
            "has `when_to_use`, which adds to the description: move it into `description`"
                .to_owned(),
        );
    }
    match keys.get("description") {
        Some(value) => Ok(Some(value.trim())),
        None => Err("needs a `description` line".to_owned()),
    }
}

/// Whether a value ends on its line: a plain one, or one quoted whole with no quote or escape
/// inside.
fn one_line(value: &str) -> bool {
    match value.chars().next() {
        Some(quote @ ('"' | '\'')) => value[1..]
            .strip_suffix(quote)
            .is_some_and(|inner| !inner.contains([quote, '\\'])),
        first => first.is_some_and(char::is_alphanumeric),
    }
}
