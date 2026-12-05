use serde_json::Value;
use std::path::Path;
use std::process::Command;

const PREFIX: &str = "\"$CLAUDE_PROJECT_DIR\"/.claude/bin/claude-hooks ";

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path))
        .unwrap_or_else(|error| panic!("read {path}: {error}"))
}

/// Every hook of a file with a top-level `hooks` object, in order, as (event, matcher, hook).
fn hooks_of(path: &str) -> Vec<(String, Option<String>, Value)> {
    let json: Value = serde_json::from_str(&read(path)).expect("parse the hooks");
    let mut found = Vec::new();
    for (event, matchers) in json["hooks"].as_object().expect("a hooks object") {
        for matcher in matchers.as_array().expect("an array of matchers") {
            let name = matcher["matcher"].as_str().map(String::from);
            for hook in matcher["hooks"].as_array().expect("a hooks array") {
                found.push((event.clone(), name.clone(), hook.clone()));
            }
        }
    }
    found
}

const TEMPLATE: &str = "AlexisBalayre/claude-code-config";

/// Whether this checkout is not the template: a copy has no release tags to read, and its owner
/// may edit the settings hooks, so neither test can hold there. CI of the template always runs them.
fn is_a_copy() -> bool {
    let pin = read("plugins/guards/PIN");
    let has_tag = Command::new("git")
        .current_dir(root())
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{}^{{commit}}", pin.trim()),
        ])
        .output()
        .is_ok_and(|out| out.status.success());
    !has_tag && std::env::var("GITHUB_REPOSITORY").as_deref() != Ok(TEMPLATE)
}

#[test]
fn the_plugin_runs_the_hooks_this_repository_wires() {
    if is_a_copy() {
        return;
    }
    assert_eq!(
        hooks_of("plugins/guards/hooks/hooks.json"),
        hooks_of(".claude/settings.json")
    );
}

#[test]
fn the_plugin_names_only_commands_the_pinned_release_ships() {
    if is_a_copy() {
        return;
    }
    // A text match of each dispatch arm in main.rs at the tag, not a run of the binary.
    let pin = read("plugins/guards/PIN");
    let tag = pin.trim();
    let shown = Command::new("git")
        .current_dir(root())
        .args(["show", &format!("{tag}:tools/hooks-rs/src/main.rs")])
        .output()
        .expect("run git");
    assert!(
        shown.status.success(),
        "the pinned tag {tag} is not in this checkout (fetch tags): {}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let main = String::from_utf8_lossy(&shown.stdout);
    for (_, _, hook) in hooks_of("plugins/guards/hooks/hooks.json") {
        let command = hook["command"].as_str().expect("a command");
        let name = command
            .strip_prefix(PREFIX)
            .unwrap_or_else(|| panic!("{command} does not run the binary"));
        assert!(
            main.contains(&format!("\"{name}\" =>")),
            "{tag} ships no {name} command"
        );
    }
}
