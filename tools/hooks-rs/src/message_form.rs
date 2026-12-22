use crate::common::{agent_work, payload, project_dir};
use crate::grant::is_request_id;
use serde_json::{json, Value};
use std::io::ErrorKind;

/// Each message type with the keys its first line must carry.
const TYPES: &[(&str, &[&str])] = &[
    ("PLAN", &["path"]),
    ("DRAFTS", &["dir"]),
    ("VERIFY", &["head"]),
    ("GREEN", &["head"]),
    ("RED", &["head", "check"]),
    ("PUSHED", &["head", "pr"]),
    ("GRANT", &["id"]),
    ("WITHDRAW", &["id"]),
    ("APPROVE", &["user", "q"]),
    ("Q", &[]),
    ("INFO", &[]),
];
const FORM: &str = "<sender> <TYPE> key=value ... on the first line, then any free text. Types: PLAN path=, DRAFTS dir=, VERIFY head=, GREEN head=, RED head= check=, PUSHED head= pr=, GRANT id=, WITHDRAW id=, APPROVE user=\"..\" q=\"..\", Q, INFO. A value holds no space unless quoted, and only user and q may be quoted. Name a file under handoffs/ by path instead of quoting it.";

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

/// Close the sender's own request `id` by removing its file, which is what `board --inbox` and
/// `grant` read. A sandboxed worker cannot write the state directory: this hook can. A request
/// already closed passes, so a repeated message does.
fn withdraw(sender: &str, id: &str) {
    if !is_request_id(id) {
        deny("id= is not a 64-hex request id");
    }
    let Some(work) = agent_work(project_dir()) else {
        deny("no state directory to withdraw from")
    };
    let request = work.join("requests").join(format!("{id}.json"));
    let failed = |error: std::io::Error| {
        if error.kind() != ErrorKind::NotFound {
            deny(&format!("request {id} is not withdrawn: {error}"));
        }
    };
    let text = match std::fs::read_to_string(&request) {
        Ok(text) => text,
        Err(error) => return failed(error),
    };
    let record: Value = serde_json::from_str(&text).unwrap_or_default();
    if record["worker"].as_str() != Some(sender) {
        deny(&format!("request {id} is not yours to withdraw"));
    }
    if let Err(error) = std::fs::remove_file(&request) {
        failed(error);
    }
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
    if kind == "WITHDRAW" {
        for (_, id) in given.iter().filter(|(key, _)| *key == "id") {
            withdraw(&sender, id);
        }
    }
}
