use serde_json::Value;

const PREFIX: &str = "\"$CLAUDE_PROJECT_DIR\"/.claude/bin/claude-hooks ";
const HOOKS: [&str; 11] = [
    "comment-pruner",
    "convention-spot-check",
    "post-compact-state",
    "quality-checks",
    "source-check",
    "frozen-paths",
    "git-safety",
    "protect-generated",
    "push-gate",
    "tool-result-size",
    "validate-file-naming",
];
const GUARDS: [&str; 5] = [
    "git-safety",
    "push-gate",
    "frozen-paths",
    "protect-generated",
    "validate-file-naming",
];

/// Return each settings hook as (event, subcommand, onFailure).
fn wired_hooks() -> Vec<(String, String, Option<String>)> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.claude/settings.json");
    let settings: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("read the settings"))
            .expect("parse the settings");
    let mut wired = Vec::new();
    for (event, matchers) in settings["hooks"].as_object().expect("a hooks object") {
        let hooks = matchers
            .as_array()
            .expect("an array of matchers")
            .iter()
            .flat_map(|matcher| matcher["hooks"].as_array().expect("a hooks array"));
        for hook in hooks {
            let command = hook["command"].as_str().expect("a command");
            let name = command
                .strip_prefix(PREFIX)
                .unwrap_or_else(|| panic!("{command} does not run the binary"));
            let on_failure = hook["onFailure"].as_str().map(String::from);
            wired.push((event.clone(), name.to_string(), on_failure));
        }
    }
    wired
}

#[test]
fn every_settings_hook_names_a_dispatched_subcommand() {
    for (_, name, _) in wired_hooks() {
        assert!(
            HOOKS.contains(&name.as_str()),
            "{name} is not a hook subcommand"
        );
    }
}

// A PreToolUse hook that fails open lets the tool call through when the binary is missing.
#[test]
fn every_pretooluse_hook_blocks_on_failure() {
    for (event, name, on_failure) in wired_hooks() {
        if event == "PreToolUse" {
            assert_eq!(
                on_failure.as_deref(),
                Some("block"),
                "{name} must fail closed"
            );
        }
    }
}

#[test]
fn every_guard_is_wired_on_pretooluse() {
    let wired = wired_hooks();
    for guard in GUARDS {
        assert!(
            wired
                .iter()
                .any(|(event, name, _)| event == "PreToolUse" && name == guard),
            "{guard} is missing from PreToolUse"
        );
    }
}

// A binary that lags the checkout runs stale guards, so every session start says so.
#[test]
fn source_check_runs_at_session_start() {
    assert!(
        wired_hooks()
            .iter()
            .any(|(event, name, _)| event == "SessionStart" && name == "source-check"),
        "source-check is missing from SessionStart"
    );
}
