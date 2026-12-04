use crate::common::{claude_dir, git, payload};
use serde_json::Value;
use std::env::var;
use std::fmt::Display;
use std::fs::read_to_string;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";

// 256-color codes, picked for dark terminals.
const DIR: u8 = 75;
const BRANCH: u8 = 183;
const MODEL: u8 = 215;
const VERSION: u8 = 245;
const SESSION: u8 = 109;
const EFFORT: u8 = 176;
const LABEL: u8 = 243;
const SEPARATOR: u8 = 240;
const GREEN: u8 = 114;
const YELLOW: u8 = 221;
const RED: u8 = 203;
const BAR_EMPTY: u8 = 238;
const INPUT: u8 = 117;
const OUTPUT: u8 = 180;
const TOTAL: u8 = 255;
const COST: u8 = 156;
const BURN: u8 = 249;

const BAR_WIDTH: usize = 28;

fn paint(color: u8, text: impl Display) -> String {
    format!("\x1b[38;5;{color}m{text}{RESET}")
}

/// Pick green below `warn`, yellow below `danger`, red from there.
fn level(percent: i64, warn: i64, danger: i64) -> u8 {
    match percent {
        _ if percent >= danger => RED,
        _ if percent >= warn => YELLOW,
        _ => GREEN,
    }
}

fn thousands(number: u64) -> String {
    let digits = number.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// The time from `now` to the epoch second `reset`, or None once it has passed.
fn time_left(reset: i64, now: i64) -> Option<String> {
    let seconds = reset.saturating_sub(now);
    if seconds <= 0 {
        return None;
    }
    let (days, hours, minutes) = (seconds / 86400, seconds % 86400 / 3600, seconds % 3600 / 60);
    Some(if days > 0 {
        format!("{days}d{hours:02}h")
    } else if hours > 0 {
        format!("{hours}h{minutes:02}m")
    } else {
        format!("{minutes}m")
    })
}

/// The name other sessions address with SendMessage, which the payload does not carry.
// It belongs to the process rather than the conversation: /clear mints a new session id under
// the same pid, a resume carries the id to a new pid. claude spawns the status line directly,
// so the parent pid names the registry entry. That is observed behaviour, not a contract,
// hence the scan as a fallback.
fn session_name(session_id: &str) -> Option<String> {
    let registry = claude_dir().join("sessions");
    let entry = |path: &Path| serde_json::from_str::<Value>(&read_to_string(path).ok()?).ok();
    let name = |entry: Value| {
        let name = entry["name"].as_str().filter(|name| !name.is_empty())?;
        Some(name.to_owned())
    };
    let own = registry.join(format!("{}.json", std::os::unix::process::parent_id()));
    entry(&own).and_then(name).or_else(|| {
        if session_id.is_empty() {
            return None;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&registry)
            .ok()?
            .filter_map(|file| Some(file.ok()?.path()))
            .filter(|file| file.extension().is_some_and(|end| end == "json"))
            .collect();
        files.sort();
        files
            .iter()
            .filter_map(|file| entry(file))
            .filter(|entry| entry["sessionId"] == session_id)
            .find_map(name)
    })
}

/// Print the three status lines for the status JSON Claude Code writes to stdin.
pub fn run() {
    let payload = payload();
    // An unreadable payload leaves the directory and model blank rather than defaulted.
    let readable = payload.is_some();
    let payload = payload.unwrap_or_default();
    let text = |pointer: &str| payload.pointer(pointer).and_then(Value::as_str);
    let number = |pointer: &str| payload.pointer(pointer).and_then(Value::as_f64);
    // A negative or absent count reads as zero.
    let count = |pointer: &str| number(pointer).unwrap_or(0.0) as u64;
    let separator = paint(SEPARATOR, " · ");

    let cwd = text("/workspace/current_dir")
        .or_else(|| text("/cwd"))
        .unwrap_or(if readable { "~" } else { "" });
    let home = var("HOME").unwrap_or_default();
    let short_cwd = match cwd.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => cwd.to_owned(),
    };
    let model = text("/model/display_name")
        .or_else(|| text("/model/id"))
        .unwrap_or(if readable { "Claude" } else { "" });
    // .worktree.branch is absent from the payload on current versions, so fall back to git.
    let branch = text("/worktree/branch")
        .filter(|branch| !branch.is_empty())
        .map(str::to_owned)
        .or_else(|| git(cwd, &["branch", "--show-current"]))
        .unwrap_or_default();

    let mut first = format!("{BOLD}{}", paint(DIR, short_cwd));
    if !branch.is_empty() {
        // Working on main violates the git workflow, so flag it.
        let color = if branch == "main" { RED } else { BRANCH };
        first += &format!("{separator}{}", paint(color, format!(" {branch}")));
    }
    first += &format!("{separator}{BOLD}{}", paint(MODEL, model));
    if let Some(version) = text("/version").filter(|version| !version.is_empty()) {
        first += &format!(" {}", paint(VERSION, format!("v{version}")));
    }
    if let Some(effort) = text("/effort/level").filter(|effort| !effort.is_empty()) {
        first += &format!(
            "{separator}{} {}",
            paint(LABEL, "eff"),
            paint(EFFORT, effort)
        );
    }
    if let Some(name) = session_name(text("/session_id").unwrap_or("")) {
        first += &format!("{separator}{}", paint(SESSION, format!("@{name}")));
    }
    println!("{first}");

    let size = count("/context_window/context_window_size");
    let tokens: u64 = [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ]
    .iter()
    .map(|key| count(&format!("/context_window/current_usage/{key}")))
    .sum();
    let reported = number("/context_window/used_percentage");
    let used = reported.unwrap_or_else(|| match size {
        0 => 0.0,
        _ => (tokens as f64 / size as f64 * 100.0).round_ties_even(),
    });
    let percent = used as i64;
    let color = level(percent, 50, 75);
    let filled = ((used / 100.0 * BAR_WIDTH as f64) as usize).min(BAR_WIDTH);
    let bar = format!(
        "{}{}",
        paint(color, "━".repeat(filled)),
        paint(BAR_EMPTY, "─".repeat(BAR_WIDTH - filled))
    );
    // The reported percentage counts against the auto-compact window, which the payload does not
    // name, so recover it from the token count; below 5% the rounding makes that guess too loose.
    // The percentage is a whole number, so a model window that fits it is the window.
    let window = match reported {
        Some(used) if used < 5.0 => 0,
        Some(used) if tokens > 0 => {
            let (low, high) = (
                tokens as f64 * 100.0 / (used + 0.5),
                tokens as f64 * 100.0 / (used - 0.5),
            );
            if (low..=high).contains(&(size as f64)) {
                size
            } else {
                let derived = (tokens as f64 * 100.0 / used / 10_000.0).round() as u64 * 10_000;
                derived.min(size)
            }
        }
        _ => size,
    };
    let of = match window {
        0 => String::new(),
        _ => format!(" {}", paint(LABEL, format!("of {}k", window / 1000))),
    };

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    let mut limits = String::new();
    for (label, window) in [("5h", "five_hour"), ("7d", "seven_day")] {
        let Some(used) = number(&format!("/rate_limits/{window}/used_percentage")) else {
            continue;
        };
        let used = used as i64;
        limits += &format!(
            "{separator}{} {}",
            paint(LABEL, label),
            paint(level(used, 50, 80), format!("{BOLD}{used}%"))
        );
        let reset = number(&format!("/rate_limits/{window}/resets_at")).unwrap_or(0.0);
        if let Some(left) = time_left(reset as i64, now) {
            limits += &format!(" {}", paint(LABEL, format!("↻{left}")));
        }
    }
    println!(
        " {} {bar} {}{of}{limits}",
        paint(LABEL, "ctx"),
        paint(color, format!("{BOLD}{percent}%"))
    );

    let input = count("/context_window/total_input_tokens");
    let output = count("/context_window/total_output_tokens");
    let cost = number("/cost/total_cost_usd").unwrap_or(0.0);
    let mut third = format!(
        " {} {BOLD}{}{separator}{} {}{separator}{BOLD}{}",
        paint(LABEL, "tkn"),
        paint(TOTAL, thousands(input.saturating_add(output))),
        paint(INPUT, format!("↓{}", thousands(input))),
        paint(OUTPUT, format!("↑{}", thousands(output))),
        paint(COST, format!("${cost:.2}"))
    );
    let milliseconds = number("/cost/total_duration_ms").unwrap_or(0.0);
    if milliseconds > 0.0 {
        let hourly = cost / (milliseconds / 3_600_000.0);
        third += &format!(" {}", paint(BURN, format!("${hourly:.2}/h")));
    }
    println!("{third}");
}
