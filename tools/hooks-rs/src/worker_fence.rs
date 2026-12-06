use crate::common::payload;
use serde_json::json;
use std::path::{Component, Path, PathBuf};

fn deny(reason: &str) -> ! {
    println!(
        "{}",
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": format!("worker-fence: {reason}"),
        }})
    );
    std::process::exit(0)
}

/// Resolve every link on the way to `path`, which may not exist yet, or None when one leads
/// nowhere.
// A dangling link is refused: the tool would create its target, wherever that is.
fn landing(path: &Path) -> Option<PathBuf> {
    let mut rest = Vec::new();
    let mut head = path;
    while head.symlink_metadata().is_err() {
        rest.push(head.file_name()?);
        head = head.parent()?;
    }
    let mut real = head.canonicalize().ok()?;
    real.extend(rest.iter().rev());
    Some(real)
}

/// Deny a file tool's write outside the worker's worktree and the handoffs directory.
// The Edit and Write tools ignore the sandbox, and the project's settings allow them anywhere:
// a deny rule cannot carve the one worktree out of that allow, so the fence is this hook.
pub fn run() {
    let roots: Vec<PathBuf> = [
        std::env::var("AGENT_WORKTREE").ok(),
        std::env::var("AGENT_WORK")
            .ok()
            .map(|work| format!("{work}/handoffs")),
    ]
    .into_iter()
    .flatten()
    .filter(|root| !root.is_empty())
    .filter_map(|root| Path::new(&root).canonicalize().ok())
    .collect();
    let payload = payload().unwrap_or_else(|| deny("unreadable request"));
    let input = &payload["tool_input"];
    // Only the text the call writes, so an edit that removes a marker still works.
    let written: Vec<&str> = [
        &input["content"],
        &input["new_string"],
        &input["new_source"],
    ]
    .into_iter()
    .chain(
        input["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|edit| &edit["new_string"]),
    )
    .filter_map(serde_json::Value::as_str)
    .collect();
    if crate::worker_permission::names_review_marker(&written.join("\n")) {
        deny("a review marker is the repository owner's own to type in a PR comment; a worker may not write one. Name it without the colon.");
    }
    let Some(named) = input["file_path"]
        .as_str()
        .or(input["notebook_path"].as_str())
    else {
        deny("the call names no file_path or notebook_path")
    };
    // `~` and `..` are spelled out of reach: the tool may expand or fold them before the OS
    // follows the links, which would land somewhere other than what this hook resolves.
    let path = Path::new(payload["cwd"].as_str().unwrap_or("/")).join(named);
    let inside = !named.starts_with('~')
        && !path.components().any(|part| part == Component::ParentDir)
        && landing(&path).is_some_and(|real| roots.iter().any(|root| real.starts_with(root)));
    if !inside {
        deny(&format!(
            "{} is outside your worktree and the handoffs directory, once links are resolved. Write only there, by a full literal path with no ~ or .. in it; a change elsewhere is the lead's to make.",
            path.display()
        ));
    }
}
