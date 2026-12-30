mod common;
use common::hook_name;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

const PAGE: &str = "docs/how-to/move-to-the-plugins.md";

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path))
        .unwrap_or_else(|error| panic!("read {path}: {error}"))
}

/// A copy of the template may hold `plugins/guards` but not the other plugins or
/// `.claude-plugin/shipped.txt`: with no shipped list there is nothing to compare, so the tests
/// skip.
fn is_a_copy() -> bool {
    !root().join("plugins/guards/PIN").is_file()
        || !root().join(".claude-plugin/shipped.txt").is_file()
}

/// The shipped list's component lines: a `held <plugin>` line names a plugin, not a component,
/// and a `limit` or `limits-for` line holds a size.
fn shipped_components() -> Vec<String> {
    read(".claude-plugin/shipped.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("held ") && !line.starts_with("limit"))
        .map(str::to_owned)
        .collect()
}

/// The local path a shipped line `<plugin>/<kind>/<name>` was copied to.
fn local_path(line: &str) -> String {
    let mut parts = line.split('/');
    let (_, kind, name) = (parts.next(), parts.next(), parts.next());
    match (kind, name.expect("a name")) {
        // Renamed when it moved: Matt Pocock's plugin has a skill of the old name.
        (Some("skills"), "house-writing-rules") => ".claude/skills/writing-for-agents/".to_owned(),
        (Some("skills"), "setup-project") => ".claude/skills/adapt-to-project/".to_owned(),
        (Some("skills"), name) => format!(".claude/skills/{name}/"),
        (Some("agents"), name) => format!(".claude/agents/{name}.md"),
        _ => panic!("{line} is neither a skill nor an agent"),
    }
}

#[test]
fn the_page_lists_the_local_path_of_each_shipped_component() {
    if is_a_copy() {
        return;
    }
    let page = read(PAGE);
    for line in shipped_components() {
        let path = local_path(&line);
        assert!(
            page.contains(&format!("`{path}`")),
            "{PAGE} does not list {path} for {line}: add a row for it"
        );
        let plugin = line.split('/').next().expect("a plugin");
        let name = line.rsplit('/').next().expect("a name");
        assert!(
            page.contains(&format!("`{plugin}:{name}`")),
            "{PAGE} does not name `{plugin}:{name}` for {line}"
        );
    }
}

#[test]
fn the_page_lists_no_path_that_is_not_shipped() {
    if is_a_copy() {
        return;
    }
    let shipped: BTreeSet<String> = shipped_components()
        .iter()
        .map(|line| local_path(line))
        .collect();
    for part in read(PAGE).split('`').skip(1).step_by(2) {
        if part.starts_with(".claude/skills/") || part.starts_with(".claude/agents/") {
            assert!(
                shipped.contains(part),
                "{PAGE} lists {part}, which .claude-plugin/shipped.txt does not ship"
            );
        }
    }
}

#[test]
fn the_page_lists_the_copied_installer_to_delete() {
    if is_a_copy() {
        return;
    }
    let page = read(PAGE);
    for path in ["tools/hooks-rs/", "setup.sh"] {
        assert!(
            page.contains(&format!("| `{path}` |")),
            "{PAGE} has no row for the installer path {path}"
        );
        assert!(
            root().join(path.trim_end_matches('/')).exists(),
            "{path} is not in this tree: the page row names a path that is gone"
        );
    }
}

#[test]
fn the_page_lists_each_hook_of_the_guards_plugin() {
    if is_a_copy() {
        return;
    }
    let page = read(PAGE);
    let json: Value =
        serde_json::from_str(&read("plugins/guards/hooks/hooks.json")).expect("parse the hooks");
    let mut count = 0;
    for matchers in json["hooks"].as_object().expect("a hooks object").values() {
        for matcher in matchers.as_array().expect("an array of matchers") {
            for hook in matcher["hooks"].as_array().expect("a hooks array") {
                let command = hook["command"].as_str().expect("a command");
                let name = hook_name(command);
                assert!(
                    page.contains(&format!("| `{name}` |")),
                    "{PAGE} has no settings row for the hook {name}"
                );
                count += 1;
            }
        }
    }
    assert!(count > 0, "the guards plugin holds no hook");
}
