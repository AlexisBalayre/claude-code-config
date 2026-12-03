use crate::common::payload;
use serde_json::json;

/// Each message type with the keys its first line must carry.
const TYPES: &[(&str, &[&str])] = &[
    ("PLAN", &["path"]),
    ("DRAFTS", &["dir"]),
    ("VERIFY", &["head"]),
    ("GREEN", &["head"]),
    ("RED", &["head", "check"]),
    ("PUSHED", &["head", "pr"]),
    ("GRANT", &["id"]),
    ("APPROVE", &["user", "q"]),
    ("Q", &[]),
    ("INFO", &[]),
];
const FORM: &str = "<sender> <TYPE> key=value ... on the first line, then any free text. Types: PLAN path=, DRAFTS dir=, VERIFY head=, GREEN head=, RED head= check=, PUSHED head= pr=, GRANT id=, APPROVE user=\"..\" q=\"..\", Q, INFO. A value holds no space unless quoted, and only user and q may be quoted. Name a file under handoffs/ by path instead of quoting it.";

fn deny(reason: &str) -> ! {
    println!(
        "{}",
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": format!("message-form: {reason}. Expected {FORM}"),
        }})
    );
    std::process::exit(0)
}

/// Split a line into `key=value` pairs; only `user` and `q` may be quoted, as `key="a b"`.
fn pairs(line: &str) -> Option<Vec<(&str, &str)>> {
    let mut out = Vec::new();
    let mut rest = line.trim();
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        if key.is_empty() || key.contains(char::is_whitespace) {
            return None;
        }
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            if !matches!(key, "user" | "q") {
                return None;
            }
            quoted.split_once('"')?
        } else {
            after.split_once(' ').unwrap_or((after, ""))
        };
        if value.is_empty() {
            return None;
        }
        out.push((key, value));
        rest = next.trim_start();
    }
    Some(out)
}

/// Deny a worker's SendMessage whose first line is not `<sender> <TYPE> key=value ...`.
// Structured messages (shutdown and plan-approval replies) are exempt: they are not prose.
pub fn run() {
    let payload = payload().unwrap_or_else(|| deny("unreadable request"));
    let Some(text) = payload["tool_input"]["message"].as_str() else {
        return;
    };
    let sender = std::env::var("AGENT_WORKER").unwrap_or_default();
    let first = text.lines().next().unwrap_or("");
    let Some((who, rest)) = first.split_once(' ') else {
        deny("the first line has no type")
    };
    if who != sender {
        deny(&format!("the sender is {who:?}, not {sender:?}"));
    }
    let (kind, keys) = rest.split_once(' ').unwrap_or((rest, ""));
    let Some((_, required)) = TYPES.iter().find(|(name, _)| *name == kind) else {
        deny(&format!("{kind:?} is not a type"))
    };
    let Some(given) = pairs(keys) else {
        deny("a key=value pair is malformed")
    };
    if let Some(missing) = required
        .iter()
        .find(|key| given.iter().all(|(k, _)| k != *key))
    {
        deny(&format!("{kind} needs {missing}="));
    }
}
