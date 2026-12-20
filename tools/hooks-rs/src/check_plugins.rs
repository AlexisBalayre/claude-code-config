//! What the marketplace and `plugins/` may ship, and whether a changed plugin raised its version.

use crate::added_lines::git_loud;
use crate::common::{git, pin_repository};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::exit;

const MARKETPLACE: &str = ".claude-plugin/marketplace.json";

/// Every skill and agent a plugin ships, one `<plugin>/<kind>/<name>` a line, so shipping one shows
/// in a diff. Read from the checked revision, since the running binary may be older than the branch.
/// A repository without it publishes no plugin this check knows: its `plugins/` may be anything.
/// A line `held <plugin>` keeps a plugin out of the marketplace: its files are checked, and nobody
/// can install it.
const SHIPPED: &str = ".claude-plugin/shipped.txt";

/// Skills private to one organization: refused even when the shipped list names them.
const NEVER: [&str; 8] = [
    "backfill-issues",
    "daily-note",
    "fix-sonar",
    "fix-wiz",
    "obsidian-vault",
    "to-epic",
    "to-issues",
    "wiz",
];

/// Manifest and marketplace keys that cannot add a component from outside the scanned folders.
const MANIFEST_KEYS: [&str; 8] = [
    "author",
    "description",
    "homepage",
    "keywords",
    "license",
    "name",
    "repository",
    "version",
];
const ENTRY_KEYS: [&str; 3] = ["description", "name", "source"];
const MARKETPLACE_KEYS: [&str; 4] = ["description", "name", "owner", "plugins"];
/// A remote entry names what it takes, so it alone may carry `skills` and `strict`.
const REMOTE_ENTRY_KEYS: [&str; 5] = ["description", "name", "skills", "source", "strict"];
/// No `ref`: only the `sha` says which commit installs.
const REMOTE_SOURCE_KEYS: [&str; 4] = ["path", "sha", "source", "url"];

pub fn run(args: &[String]) {
    pin_repository("check-plugins");
    let [base, head] = args else {
        eprintln!("check-plugins: usage: claude-hooks check-plugins <base> <head>");
        exit(1);
    };
    let problems = problems(base, head).unwrap_or_else(|code| exit(code));
    for problem in &problems {
        eprintln!("check-plugins: {problem}");
    }
    if !problems.is_empty() {
        exit(1);
    }
}

/// What is wrong with the plugins at `head`, counting version bumps from `base`.
pub fn problems(base: &str, head: &str) -> Result<Vec<String>, i32> {
    let listing = git_loud(&["ls-tree", "-r", "-z", "--full-tree", head])?;
    // path to mode
    let tree: BTreeMap<&str, &str> = listing
        .split('\0')
        .filter_map(|entry| entry.split_once('\t'))
        .map(|(meta, path)| (path, meta.split(' ').next().unwrap_or("")))
        .collect();
    // path to blob id, for the plugin files that copy a `.claude/` original
    let oids: BTreeMap<&str, &str> = listing
        .split('\0')
        .filter_map(|entry| entry.split_once('\t'))
        .filter_map(|(meta, path)| Some((path, meta.split(' ').nth(2)?)))
        .collect();
    let changed = git_loud(&["diff", "--name-only", "--no-renames", "-z", base, head])?;
    let changed: Vec<&str> = changed
        .split('\0')
        .filter(|path| !path.is_empty())
        .collect();
    let list_at = |revision: &str| git(".", &["show", &format!("{revision}:{SHIPPED}")]);
    let list = list_at(head);
    // The base's list too, so that removing the file cannot turn the check off.
    if list.is_none() && list_at(base).is_none() {
        return Ok(Vec::new());
    }
    let list = list.unwrap_or_default();
    let shipped: Vec<&str> = list.lines().map(str::trim).collect();
    let held: Vec<&str> = shipped
        .iter()
        .filter_map(|line| line.strip_prefix("held "))
        .collect();

    let mut found = Vec::new();
    // plugin to the files its symlinks point at
    let mut plugins: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (&path, &mode) in &tree {
        let Some(inside) = path.strip_prefix("plugins/") else {
            continue;
        };
        let Some((plugin, file)) = inside.split_once('/') else {
            found.push(format!("{path} belongs to no plugin"));
            continue;
        };
        let links = plugins.entry(plugin).or_default();
        let parts: Vec<&str> = file.split('/').collect();
        let component = match parts[..] {
            [".claude-plugin", "plugin.json"] | ["README.md"] | ["LICENSE"] => None,
            ["PIN"] | ["hooks", "hooks.json"] | ["scripts", "claude-hooks-setup"]
                if plugin == "guards" =>
            {
                None
            }
            // Pages and the worker templates the binary reads: Claude Code loads neither.
            ["docs", .., file] if plugin == "guards" && file.ends_with(".md") => None,
            ["worker", "worker-prompt.md" | "worker-settings.json" | "workers.tmux.conf"]
                if plugin == "guards" =>
            {
                None
            }
            // The one plugin that is a mod.
            ["hooks", "hooks.json" | "register.tsx"]
            | ["test", "lead-board.test.tsx"]
            | ["tsconfig.json" | ".gitignore"]
                if plugin == "lead-board" =>
            {
                None
            }
            ["skills", name, _, ..] => Some(("skills", name, parts[2..] == ["SKILL.md"])),
            ["agents", file] if file.ends_with(".md") => {
                Some(("agents", file.trim_end_matches(".md"), true))
            }
            _ => {
                found.push(format!("{path} is outside what a plugin may hold"));
                continue;
            }
        };
        let defines = component.is_some_and(|(_, _, defines)| defines);
        if mode == "120000" {
            let target = git(".", &["show", &format!("{head}:{path}")])
                .and_then(|link| resolve(path, &link));
            let private = target.as_deref().and_then(|target| {
                let mut parts = target.split('/').map(|part| part.trim_end_matches(".md"));
                parts.find(|part| NEVER.contains(part))
            });
            if let Some(name) = private {
                found.push(format!("{path}: {name} must never ship in a plugin"));
            }
            match target {
                Some(target)
                    if !defines
                        && tree
                            .get(target.as_str())
                            .is_some_and(|mode| mode.starts_with("100")) =>
                {
                    links.push(target)
                }
                _ => found.push(format!(
                    "{path} must be a regular file, or a link beside one to a tracked file"
                )),
            }
            continue;
        }
        // A copy of a file still kept under `.claude/` must match it byte for byte.
        let original = format!(".claude/{file}");
        if component.is_some()
            && tree
                .get(original.as_str())
                .is_some_and(|mode| mode.starts_with("100"))
            && oids.get(original.as_str()) != oids.get(path)
        {
            found.push(format!("{path} differs from its original {original}"));
        }
        let Some((kind, name, true)) = component else {
            continue;
        };
        if NEVER.contains(&name) {
            found.push(format!("{path}: {name} must never ship in a plugin"));
        } else if !shipped.contains(&format!("{plugin}/{kind}/{name}").as_str()) {
            found.push(format!("{path} is not in the shipped list, {SHIPPED}"));
        }
        let text = git(".", &["show", &format!("{head}:{path}")]).unwrap_or_default();
        if frontmatter_name(&text) != Some(name) {
            found.push(format!("{path} must name itself {name} in its frontmatter"));
        }
    }
    // A skill folder without a SKILL.md would hold files the list above never saw.
    for &path in tree.keys() {
        let parts: Vec<&str> = path.split('/').collect();
        if let ["plugins", plugin, "skills", name, ..] = parts[..] {
            let skill = format!("plugins/{plugin}/skills/{name}/SKILL.md");
            if !tree.contains_key(skill.as_str()) {
                found.push(format!("{path} has no {skill}"));
            }
        }
    }

    // Each shipped skill or agent has its file.
    for line in &shipped {
        let file = match line.split('/').collect::<Vec<_>>()[..] {
            [plugin, "skills", name] => format!("plugins/{plugin}/skills/{name}/SKILL.md"),
            [plugin, "agents", name] => format!("plugins/{plugin}/agents/{name}.md"),
            _ => continue,
        };
        if !tree.contains_key(file.as_str()) {
            found.push(format!("{SHIPPED} lists {line}, which has no {file}"));
        }
    }
    // A skill folder kept under .claude/ and copied into a plugin holds the same files in both.
    let regular = |path: &str| tree.get(path).is_some_and(|mode| mode.starts_with("100"));
    for &path in tree.keys() {
        let parts: Vec<&str> = path.split('/').collect();
        match parts[..] {
            [".claude", "skills", name, ..]
                if regular(&format!(".claude/skills/{name}/SKILL.md")) =>
            {
                let rest = parts[3..].join("/");
                for plugin in plugins.keys() {
                    let copy = format!("plugins/{plugin}/skills/{name}");
                    if tree.contains_key(format!("{copy}/SKILL.md").as_str())
                        && !tree.contains_key(format!("{copy}/{rest}").as_str())
                    {
                        found.push(format!("{path} has no copy {copy}/{rest}"));
                    }
                }
            }
            ["plugins", _, "skills", name, ..]
                if regular(path)
                    && regular(&format!(".claude/skills/{name}/SKILL.md"))
                    && !tree.contains_key(
                        format!(".claude/skills/{name}/{}", parts[4..].join("/")).as_str(),
                    ) =>
            {
                found.push(format!(
                    "{path} has no original under .claude/skills/{name}"
                ));
            }
            _ => {}
        }
    }

    let listed = marketplace(head, &tree, &mut found);
    for plugin in plugins.keys() {
        let is_listed = listed.iter().any(|name| name == plugin);
        if held.contains(plugin) == is_listed {
            found.push(if is_listed {
                format!("plugins/{plugin} is held in {SHIPPED} but listed in {MARKETPLACE}")
            } else {
                format!("plugins/{plugin} is not listed in {MARKETPLACE}")
            });
        }
    }
    for name in &listed {
        if !plugins.contains_key(name.as_str()) {
            found.push(format!("{MARKETPLACE} lists {name}, which has no folder"));
        }
    }

    for (plugin, links) in &plugins {
        let manifest = format!("plugins/{plugin}/.claude-plugin/plugin.json");
        let Some(json) = json_at(head, &manifest) else {
            found.push(format!("{manifest} is missing or is not JSON"));
            continue;
        };
        unknown_keys(&json, &MANIFEST_KEYS, &manifest, &mut found);
        if json["name"].as_str() != Some(plugin) {
            found.push(format!("{manifest} must name the plugin {plugin}"));
        }
        let Some(version) = version(&json) else {
            found.push(format!("{manifest} needs a version of the form X.Y.Z"));
            continue;
        };
        let folder = format!("plugins/{plugin}/");
        // A plugin's `docs/` pages are read from the checkout, never loaded: they need no new version.
        let docs = format!("{folder}docs/");
        let touched = changed.iter().any(|path| {
            (path.starts_with(&folder) && !path.starts_with(&docs))
                || links.iter().any(|link| link == path)
        });
        let before = json_at(base, &manifest).and_then(|json| self::version(&json));
        if let Some(before) = before.filter(|before| touched && version <= *before) {
            let [major, minor, patch] = before;
            found.push(format!(
                "plugins/{plugin} changed: raise its version above {major}.{minor}.{patch}"
            ));
        }
    }
    Ok(found)
}

/// A plugin fetched from another repository. Its files are not in this tree, so its entry is all
/// the check can hold: one commit, and the skills taken from it.
fn remote_entry(entry: &Value, tree: &BTreeMap<&str, &str>, found: &mut Vec<String>) {
    let name = entry["name"].as_str().unwrap_or_default();
    let source = &entry["source"];
    unknown_keys(entry, &REMOTE_ENTRY_KEYS, MARKETPLACE, found);
    unknown_keys(source, &REMOTE_SOURCE_KEYS, MARKETPLACE, found);
    let text = |key: &str| source[key].as_str().unwrap_or_default();
    let sha = text("sha");
    let skills = entry["skills"].as_array().map_or(&[][..], Vec::as_slice);
    let folder = format!("plugins/{name}/");
    let shadowed = format!("is remote, so {folder} must not exist");
    let rules = [
        (entry["strict"] == false, "needs \"strict\": false"),
        (text("source") == "git-subdir", "needs a git-subdir source"),
        (text("url").starts_with("https://"), "needs an https url"),
        (
            sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "needs a sha of 40 hex digits",
        ),
        (!skills.is_empty(), "needs a list of skills"),
        (
            plain_parts(text("path")).is_some(),
            "needs a path of plain folder names",
        ),
        (
            !tree.keys().any(|path| path.starts_with(&folder)),
            &shadowed,
        ),
    ];
    for (_, problem) in rules.iter().filter(|(holds, _)| !holds) {
        found.push(format!("{MARKETPLACE}: {name} {problem}"));
    }
    let mut written = plain_parts(text("path")).unwrap_or_default();
    for skill in skills {
        let below = skill.as_str().and_then(|path| path.strip_prefix("./"));
        match below.and_then(plain_parts) {
            Some(parts) => written.extend(parts),
            None => found.push(format!(
                "{MARKETPLACE}: the skill {skill} of {name} must be a path below ./"
            )),
        }
    }
    for private in written.iter().filter(|part| NEVER.contains(part)) {
        found.push(format!(
            "{MARKETPLACE}: {private} must never ship in a plugin"
        ));
    }
}

/// The folder names of a relative path, or None when one of them could name another place.
fn plain_parts(path: &str) -> Option<Vec<&str>> {
    let plain = |part: &&str| {
        !matches!(*part, "" | "." | "..")
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    Some(path.split('/').collect::<Vec<_>>()).filter(|parts| parts.iter().all(plain))
}

/// The plugin names the marketplace lists from this tree, each sourced from its own folder.
fn marketplace(head: &str, tree: &BTreeMap<&str, &str>, found: &mut Vec<String>) -> Vec<String> {
    if !tree.contains_key(MARKETPLACE) {
        return Vec::new();
    }
    let json = json_at(head, MARKETPLACE).unwrap_or_default();
    unknown_keys(&json, &MARKETPLACE_KEYS, MARKETPLACE, found);
    let Some(entries) = json["plugins"].as_array() else {
        found.push(format!("{MARKETPLACE} is not JSON with a plugins list"));
        return Vec::new();
    };
    let mut names = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in entries {
        let name = entry["name"].as_str().unwrap_or_default();
        if name.is_empty() {
            found.push(format!("{MARKETPLACE}: an entry needs a name"));
        } else if !seen.insert(name) {
            found.push(format!("{MARKETPLACE} lists {name} twice"));
        }
        if entry["source"].is_object() {
            remote_entry(entry, tree, found);
            continue;
        }
        unknown_keys(entry, &ENTRY_KEYS, MARKETPLACE, found);
        if entry["source"].as_str() != Some(&format!("./plugins/{name}")) {
            found.push(format!(
                "{MARKETPLACE}: the source of {name} must be ./plugins/{name}"
            ));
        }
        names.push(name.to_owned());
    }
    names
}

fn unknown_keys(json: &Value, known: &[&str], file: &str, found: &mut Vec<String>) {
    for key in json.as_object().into_iter().flat_map(|map| map.keys()) {
        if !known.contains(&key.as_str()) {
            found.push(format!("{file}: the key {key} is not allowed"));
        }
    }
}

fn json_at(revision: &str, path: &str) -> Option<Value> {
    serde_json::from_str(&git(".", &["show", &format!("{revision}:{path}")])?).ok()
}

fn version(manifest: &Value) -> Option<[u64; 3]> {
    let parts: Vec<u64> = manifest["version"]
        .as_str()?
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// The repository path a relative link at `path` points at, or None when it leaves the repository.
fn resolve(path: &str, link: &str) -> Option<String> {
    let mut at = PathBuf::from(path);
    at.pop();
    for part in Path::new(link).components() {
        match part {
            Component::ParentDir => {
                if !at.pop() {
                    return None;
                }
            }
            Component::Normal(name) => at.push(name),
            Component::CurDir => {}
            _ => return None,
        }
    }
    at.to_str().map(str::to_owned)
}

fn frontmatter_name(text: &str) -> Option<&str> {
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return None;
    }
    lines
        .take_while(|line| *line != "---")
        .find_map(|line| line.strip_prefix("name:"))
        .map(str::trim)
}
