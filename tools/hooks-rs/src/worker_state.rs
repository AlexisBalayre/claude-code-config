use crate::common::kill0;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// What Claude Code records about a running session.
pub struct Session {
    pub status: String,
    /// When the session took that status, in ms since the epoch; the far future when unsaid.
    pub since: u64,
    pub cwd: String,
}

/// The live sessions of `<home>/.claude/sessions/<pid>.json` by name, the latest of each name.
pub fn sessions(home: &Path) -> HashMap<String, Session> {
    let mut live: HashMap<String, Session> = HashMap::new();
    let Ok(files) = std::fs::read_dir(home.join(".claude/sessions")) else {
        return live;
    };
    for path in files.flatten().map(|file| file.path()) {
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let Some(record) = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        else {
            continue;
        };
        let (Some(name), Some(pid)) = (record["name"].as_str(), record["pid"].as_u64()) else {
            continue;
        };
        // EPERM is a process this one may not signal, which runs all the same.
        if ![0, libc::EPERM].contains(&kill0(&pid.to_string())) {
            continue;
        }
        let text = |key: &str| record[key].as_str().unwrap_or_default().to_owned();
        let session = Session {
            status: text("status"),
            since: record["statusUpdatedAt"]
                .as_u64()
                .or_else(|| record["updatedAt"].as_u64())
                .unwrap_or(u64::MAX),
            cwd: text("cwd"),
        };
        // A pid the system reused keeps an old session's file alive beside the new one.
        if live.get(name).is_none_or(|kept| kept.since < session.since) {
            live.insert(name.to_owned(), session);
        }
    }
    live
}
