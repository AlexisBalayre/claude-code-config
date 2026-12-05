//! `audit-round <worker> [--body <file>]`: the lead's pre-push audit of a worker's round in one
//! command, read from the lead's store alone.

use crate::lead_store::{audit_branch, refuse, Lead};
use crate::ready_check::{body_layout, clean, sha7};
use crate::worker_permission::issue_of;
use std::path::Path;
use std::process::exit;

const USAGE: &str = "usage: claude-hooks audit-round <worker> [--body <file>]";

pub fn run(args: &[String]) {
    let (worker, body) = match args {
        [worker] => (worker, None),
        [worker, flag, file] if flag == "--body" => (worker, Some(file)),
        _ => refuse("audit-round", USAGE),
    };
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
    let branch = format!("feature/issue-{issue}");
    let texts = body.as_slice();
    let (head, base, verdict) = audit_branch("audit-round", &lead, &branch, &terms, texts, true);
    let read = |args: &[&str]| {
        lead.read(args)
            .unwrap_or_else(|| refuse("audit-round", "git could not read the range"))
    };

    println!("head: {head}");
    println!("base: {base}");
    let range = format!("{base}..{head}");
    let log = read(&[
        "log",
        "--no-show-signature",
        "--reverse",
        "--format=%H%x09%(trailers:key=Agent-Session,valueonly,separator=%x20)%x09%s",
        &range,
    ]);
    let mut unsigned = Vec::new();
    for row in log.lines() {
        let mut parts = row.splitn(3, '\t');
        let (id, sessions, subject) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        let signed = sessions.split(' ').any(|session| session == worker);
        if !signed {
            unsigned.push(sha7(id).to_owned());
        }
        let trailer = if signed { worker.as_str() } else { "MISSING" };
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

fn clean_lines(text: &str) -> String {
    text.lines().map(clean).collect::<Vec<_>>().join("\n")
}
