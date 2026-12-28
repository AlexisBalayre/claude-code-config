//! A worker window's line in the `w` tree, and the snapshot of PR states it reads: the tree
//! opens with no network call, so `board` leaves what it read in the state directory.

use crate::worker_permission::leading_issue;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const SNAPSHOT: &str = "logs/board-prs.json";

/// A snapshot older than this many seconds shows its age beside the PR.
const STALE: u64 = 600;

const TITLE_CHARS: usize = 60;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// `seconds` in its largest whole unit.
pub(crate) fn span(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

/// Keep each issue's newest PR and its state word, from `(pr, state)` pairs.
pub(crate) fn save<'a>(
    work: &Path,
    prefix: &str,
    prs: impl Iterator<Item = (&'a Value, &'a str)>,
) -> std::io::Result<()> {
    let mut newest: Map<String, Value> = Map::new();
    for (pr, state) in prs {
        // A fork names its branch as it likes, so it could pose as a worker's PR.
        if pr["isCrossRepository"] != false {
            continue;
        }
        let Some(issue) = pr["headRefName"]
            .as_str()
            .and_then(|branch| branch.strip_prefix(prefix)?.strip_prefix("/issue-"))
            .and_then(leading_issue)
        else {
            continue;
        };
        let number = pr["number"].as_u64().unwrap_or_default();
        if newest
            .get(issue)
            .is_none_or(|kept| kept["number"].as_u64() < Some(number))
        {
            newest.insert(issue.to_owned(), json!({"number": number, "state": state}));
        }
    }
    // Renamed into place: the status line may read it at any time.
    crate::common::ensure_dir(&work.join("logs"))?;
    let next = work.join(format!("{SNAPSHOT}.tmp"));
    let text = json!({"at": now(), "prs": newest}).to_string();
    crate::common::write_nofollow(&next, text.as_bytes())?;
    std::fs::rename(next, work.join(SNAPSHOT))
}

/// The line's PR part, as `(colour, text)`.
fn pr_part(work: &Path, issue: &str) -> (u8, String) {
    let Some(snapshot) = std::fs::read_to_string(work.join(SNAPSHOT))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        return (180, "PR ?".to_owned());
    };
    let pr = &snapshot["prs"][issue];
    // Only a word listed here reaches tmux, which expands what it draws.
    let (colour, mut text) = match (pr["number"].as_u64(), pr["state"].as_str()) {
        (Some(number), Some(state)) => {
            let (colour, word) = match state {
                "draft" => (141, state),
                "CI failed" => (203, state),
                "CI pending" => (221, state),
                "ready" => (114, state),
                "open" => (255, state),
                _ => match state.strip_suffix(" important") {
                    Some(count) if count.parse::<u64>().is_ok() => (208, state),
                    _ => (180, "unknown"),
                },
            };
            // `##` is how a format draws one `#`.
            (colour, format!("##{number} {word}"))
        }
        _ => (244, "no PR".to_owned()),
    };
    let old = now().saturating_sub(snapshot["at"].as_u64().unwrap_or(0));
    if old > STALE {
        text.push_str(&format!(" ({} old)", span(old)));
    }
    (colour, text)
}

/// A format character that draws nothing or reorders the text around it.
fn hidden(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200d}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The title as text a format draws unchanged.
fn plain(title: &str) -> String {
    let cut: String = (title
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !hidden(*c)))
    .take(TITLE_CHARS)
    .collect();
    // tmux reads an argument's closing `;` as the end of its command.
    cut.trim_end_matches(';').replace('#', "##")
}

/// The line the tree shows for a worker, after its window's name: `colour`, `word` and `age`
/// are its state's, `issue` its number and `title` the one its window keeps.
pub(crate) fn line(
    work: &Path,
    (colour, word, age): (&str, &str, Option<String>),
    issue: &str,
    title: &str,
) -> String {
    let age = age.map_or_else(String::new, |age| format!(" {age}"));
    let (pr_colour, pr) = pr_part(work, issue);
    format!(
        "#[bg={colour},fg=colour16,bold] {word} #[default]{age}  #[fg=colour{pr_colour}]{pr}#[default]  {}",
        plain(title)
    )
}
