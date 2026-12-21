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

/// Three kinds of tree hold these tests:
/// - a tree with no `plugins/guards/PIN`, such as one that holds the plugins only under
///   `vendor/claude-code-config/`, has no plugin to check, so both tests skip;
/// - a copy made by the README Quickstart's `cp -R` takes `.claude/`, `docs/`, `tools/`,
///   `plugins/guards` and `plugins/lead-board` (the hooks crate's build script needs the first
///   plugin's worker templates, and the lead finds its board in the second), but not `.git`: it
///   has no release tags, and its `origin` is its owner's repository, or none. The pinned-commands
///   test skips there on the missing tag, and the settings test skips on a foreign `origin`;
/// - a "Use this template" copy holds the plugin but is no longer the template: its owner edits
///   the settings and it has no release tags, so both tests skip there too, which the
///   `origin` remote tells;
/// - the template itself, and the lead's verify checkout, run them. That checkout is a worktree
///   of a bare store made by `git init`, fetched by URL with no `git remote add`, so it has no
///   `origin` at all and no tags.
fn is_a_copy() -> bool {
    !root().join("plugins/guards/PIN").is_file()
}

/// Whether `origin` names the template, in its https or ssh form, or does not exist.
fn origin_is_the_template_or_absent() -> bool {
    let out = Command::new("git")
        .current_dir(root())
        .args(["remote", "get-url", "origin"])
        .output()
        .expect("run git");
    if !out.status.success() {
        return true;
    }
    let url = String::from_utf8_lossy(&out.stdout);
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    url.ends_with(&format!("github.com/{TEMPLATE}"))
        || url.ends_with(&format!("github.com:{TEMPLATE}"))
}

/// The build script panics without `plugins/guards/worker`, and the lead starts with no board
/// without `plugins/lead-board`: the Quickstart's copy must take both, or its tree does not build.
#[test]
fn the_quickstart_copies_the_plugins_the_crate_needs() {
    let Ok(readme) = std::fs::read_to_string(root().join("README.md")) else {
        return;
    };
    let Some(copy) = readme.lines().find(|line| line.contains("cp -R plugins/")) else {
        // A project's own README has no Quickstart to lose; the template's, by its title, does.
        assert!(
            !readme.starts_with("# claude-code-config\n"),
            "the README Quickstart has no `cp -R plugins/...` line"
        );
        return;
    };
    for plugin in ["guards", "lead-board"] {
        assert!(
            copy.contains(&format!("plugins/{plugin} ")),
            "the README Quickstart's copy does not take plugins/{plugin}: {copy}"
        );
    }
}

/// Whether this tree is the template itself. A copy by the Quickstart takes no `.claude-plugin/`.
fn is_the_template() -> bool {
    !is_a_copy() && root().join(".claude-plugin").is_dir() && origin_is_the_template_or_absent()
}

/// A reader installs what the Quickstart names, so it names what the settings enable.
#[test]
fn the_readme_opens_with_the_install_of_every_enabled_plugin() {
    if !is_the_template() {
        return;
    }
    let readme = read("README.md");
    assert_eq!(
        readme.lines().find(|line| line.starts_with("## ")),
        Some("## Quickstart")
    );
    let settings: Value =
        serde_json::from_str(&read(".claude/settings.json")).expect("parse the settings");
    for id in settings["enabledPlugins"]
        .as_object()
        .expect("an enabledPlugins object")
        .keys()
    {
        let install = match id.strip_suffix("@claude-code-config") {
            Some(name) => format!("claude plugin install {name} --marketplace {TEMPLATE} "),
            None => format!("claude plugin install {id} "),
        };
        assert!(readme.contains(&install), "the README has no `{install}`");
    }
    let marketplaces = settings["extraKnownMarketplaces"]
        .as_object()
        .expect("an extraKnownMarketplaces object");
    for source in marketplaces.values().map(|market| &market["source"]) {
        if let Some(tag) = source["ref"].as_str() {
            let repo = source["repo"].as_str().expect("a marketplace repository");
            let add = format!("claude plugin marketplace add {repo}#{tag}\n");
            assert!(readme.contains(&add), "the README has no `{add}`");
        }
    }
}

/// What a plugin can carry lives in a plugin (ADR 0005): a file added here needs a reason.
#[test]
fn claude_directory_tracks_only_what_a_plugin_cannot_carry() {
    if !is_the_template() {
        return;
    }
    let out = Command::new("git")
        .current_dir(root())
        .args(["ls-files", ".claude"])
        .output()
        .expect("run git");
    assert!(out.status.success(), "git ls-files failed");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .collect::<Vec<_>>(),
        [
            ".claude/project.env",
            ".claude/rules/README.md",
            ".claude/rules/core-conventions.md",
            ".claude/rules/testing-conventions.md",
            ".claude/settings.json",
        ]
    );
}

/// Wired in `settings.json` too, each hook would run twice.
#[test]
fn this_repository_takes_its_hooks_from_the_guards_plugin() {
    if is_a_copy() {
        return;
    }
    if !origin_is_the_template_or_absent() {
        eprintln!("SKIPPED the settings check: origin is not {TEMPLATE}, so this is a copy");
        return;
    }
    let json = |path: &str| -> Value { serde_json::from_str(&read(path)).expect("parse the JSON") };
    let settings = json(".claude/settings.json");
    assert!(
        settings.get("hooks").is_none(),
        "settings.json wires hooks beside the guards plugin"
    );
    let enabled = settings["enabledPlugins"]
        .as_object()
        .expect("an enabledPlugins object");
    assert_eq!(
        enabled.get("guards@claude-code-config"),
        Some(&Value::Bool(true))
    );
    let marketplace = json(".claude-plugin/marketplace.json");
    let listed: Vec<&str> = marketplace["plugins"]
        .as_array()
        .expect("a plugin list")
        .iter()
        .filter_map(|plugin| plugin["name"].as_str())
        .collect();
    for id in enabled.keys() {
        if let Some(name) = id.strip_suffix("@claude-code-config") {
            assert!(
                listed.contains(&name),
                "the marketplace does not list {name}"
            );
        }
    }
}

/// A guard under the wrong matcher runs on none of the calls it must refuse.
#[test]
fn each_guard_matches_the_tools_it_guards() {
    if is_a_copy() {
        return;
    }
    let hooks = hooks_of("plugins/guards/hooks/hooks.json");
    for (matcher, name) in [
        ("Bash", "git-safety"),
        ("Bash", "push-gate"),
        ("Edit|Write|NotebookEdit", "frozen-paths"),
        ("Edit|Write", "protect-generated"),
        ("Write", "validate-file-naming"),
    ] {
        let command = format!("{PREFIX}{name}");
        assert!(
            hooks.iter().any(|(event, matched, hook)| {
                event == "PreToolUse"
                    && matched.as_deref() == Some(matcher)
                    && hook["command"] == command.as_str()
                    && hook["onFailure"] == "block"
            }),
            "no blocking {name} hook on {matcher}"
        );
    }
}

/// The match is on the text `"<name>" =>` in the pinned `main.rs`, not on the release's real
/// command table: a name in a comment or another match arm would pass too.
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
    if !shown.status.success() {
        // The template's CI fetches the pinned tag. A local verify checkout fetches none, and a copy's
        // CI has none to fetch: both skip.
        let missing = format!(
            "the pinned tag {tag} (plugins/guards/PIN) is not in this checkout: fetch tags, or if {tag} is not a release, pick an existing one: {}",
            String::from_utf8_lossy(&shown.stderr)
        );
        assert!(
            std::env::var("GITHUB_REPOSITORY").as_deref() != Ok(TEMPLATE),
            "{missing}"
        );
        eprintln!("SKIPPED the pinned-commands check: {missing}");
        return;
    }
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
