//! `audit-round <worker> [--body <file>] [--title <text>] [--diff]`: the lead's pre-push audit of a
//! worker's round in one command, read from the lead's store alone.

use crate::lead_store::{audit_branch, refuse, Lead};
use crate::plugin_export::print_lines;
use crate::push_check::{unsigned, TRAILER_FORMAT};
use crate::ready_check::{body_layout, clean, sha7};
use crate::worker_permission::issue_of;
use std::path::Path;
use std::process::exit;

const USAGE: &str =
    "usage: claude-hooks audit-round <worker> [--body <file>] [--title <text>] [--diff]";
/// Past this `--diff` prints no line of the diff: `tool-result-size` warns past 20,000 characters,
/// which the audit lines share, and a diff cut to fit would read as the whole one.
const DIFF_BYTES: usize = 14_000;

pub fn run(args: &[String]) {
    let [worker, options @ ..] = args else {
        refuse("audit-round", USAGE)
    };
    let (mut body, mut title, mut diff) = (None, None, false);
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        if flag == "--diff" && !diff {
            diff = true;
            continue;
        }
        match (flag.as_str(), options.next()) {
            ("--body", Some(file)) if body.is_none() => body = Some(file),
            ("--title", Some(text)) if title.is_none() => title = Some(text),
            _ => refuse("audit-round", USAGE),
        }
    }
    let Some(issue) = issue_of(worker) else {
        refuse("audit-round", "the worker name must be <handle>-<N>")
    };
    // A PR text lies where a worker writes: a link there must not send the read elsewhere.
    let body = body.map(|file| {
        let text = crate::common::read_nofollow(Path::new(file)).unwrap_or_else(|| {
            refuse(
                "audit-round",
                &format!("{file}: cannot read it, or it is a link"),
            )
        });
        (file.as_str(), text)
    });
    let lead = Lead::new("audit-round");
    // The terms stay in the lead's private directory: no flag, and a hit names its term by its
    // number in the file (`term #2`), never by the name. Only a missing file means no terms: any
    // other failure to see it would pass a round the terms were never checked against.
    let list = lead.work.join("private/audit-terms.txt");
    let terms: Vec<String> = match std::fs::symlink_metadata(&list) {
        Ok(_) => {
            let read = crate::common::read_nofollow(&list).unwrap_or_else(|| {
                refuse(
                    "audit-round",
                    "the terms file cannot be read, or it is a link",
                )
            });
            let lines = read.lines().map(str::trim);
            lines
                .filter(|term| !term.is_empty())
                .map(str::to_owned)
                .collect()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => refuse("audit-round", &format!("the terms file: {error}")),
    };
    let branch = lead.branch_of("audit-round", issue);
    let texts: Vec<(&str, String)> = body
        .iter()
        .cloned()
        .chain(title.map(|title| ("title", title.to_owned())))
        .collect();
    let (head, base, verdict) = audit_branch("audit-round", &lead, &branch, &terms, &texts, true);
    let read = |args: &[&str]| {
        lead.read(args)
            .unwrap_or_else(|| refuse("audit-round", "git could not read the range"))
    };

    println!("head: {head}");
    println!("base: {base}");
    let range = format!("{base}..{head}");
    // The same read and test as the push's own check: each value of a commit's trailer is
    // compared whole.
    let trailers = read(&["log", "--no-show-signature", TRAILER_FORMAT, &range]);
    let unsigned = unsigned(&trailers, worker);
    let subjects = read(&[
        "log",
        "--no-show-signature",
        "--reverse",
        "--format=%H%x09%s",
        &range,
    ]);
    for row in subjects.lines() {
        let (id, subject) = row.split_once('\t').unwrap_or((row, ""));
        let trailer = if unsigned.contains(&sha7(id)) {
            "MISSING"
        } else {
            worker
        };
        println!("{} Agent-Session: {trailer} {}", sha7(id), clean(subject));
    }
    let stat = read(&[
        "-c",
        "core.quotePath=false",
        "diff",
        "--stat",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        &base,
        &head,
    ]);
    println!("{}", clean_lines(&stat));
    if diff {
        print_diff(&lead, &base, &head);
    }
    for line in &verdict {
        println!("{}", clean(line));
    }

    let mut failed = Vec::new();
    if !unsigned.is_empty() {
        println!(
            "trailer: FAIL no Agent-Session: {worker} on {}",
            unsigned.join(" ")
        );
        failed.push("trailer");
    } else {
        println!("trailer: ok");
    }
    let hits: Vec<&String> = verdict
        .iter()
        .filter(|line| line.starts_with("AUDIT hit "))
        .collect();
    let dashed = hits.iter().any(|line| line.starts_with("AUDIT hit dash "));
    if hits.iter().any(|line| !line.starts_with("AUDIT hit dash ")) {
        failed.push("audit");
    }
    println!("dash: {}", if dashed { "FAIL" } else { "ok" });
    if dashed {
        failed.push("dash");
    }
    match &body {
        None => println!("body: skipped (no --body)"),
        Some((_, text)) => {
            let wrong = body_layout(text);
            if wrong.is_empty() {
                println!("body: ok");
            } else {
                println!("body: FAIL {}", wrong.join(", "));
                failed.push("body");
            }
        }
    }
    if failed.is_empty() {
        println!("PASS");
    } else {
        println!("FAIL: {}", failed.join(", "));
        exit(1)
    }
}

/// The net diff of `base` against `head`, each line as `plugin-export` shows one, so that no
/// character of it is hidden. A long one goes whole to a log and only its size is printed.
fn print_diff(lead: &Lead, base: &str, head: &str) {
    // `--text` and no textconv, so that no attribute or binary content empties a file's diff.
    let args = [
        "-c",
        "core.quotePath=false",
        "diff",
        "-U3",
        "--text",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--submodule=short",
        "--ignore-submodules=none",
        base,
        head,
    ];
    let raw = lead
        .read_bytes(&args)
        .unwrap_or_else(|| refuse("audit-round", "git could not read the range"));
    let mut text = Vec::new();
    print_lines(&mut text, &raw).expect("write to memory");
    let lines = text.iter().filter(|&&byte| byte == b'\n').count();
    let size = format!("diff: {lines} lines, {} bytes", text.len());
    println!("store: {}", lead.store().display());
    if text.len() <= DIFF_BYTES {
        println!("{size}");
        print!("{}", String::from_utf8_lossy(&text));
        return;
    }
    let logs = lead.work.join("logs");
    let log = logs.join(format!("audit-diff-{}.diff", sha7(head)));
    crate::common::ensure_dir(&logs)
        .and_then(|()| crate::common::write_nofollow(&log, &text))
        .unwrap_or_else(|error| {
            refuse(
                "audit-round",
                &format!("{}: cannot write the diff: {error}", log.display()),
            )
        });
    println!(
        "{size}, NOT SHOWN: unread until you read {} to its end",
        log.display()
    );
}

fn clean_lines(text: &str) -> String {
    text.lines().map(clean).collect::<Vec<_>>().join("\n")
}
