//! The check of `worker-secrets` on what a worker posts as a comment: no home path, email or
//! token. It reads the command's text, so it guards a habit and is no boundary.

use crate::audit::leak_kind;
use crate::common::agent_work;
use crate::worker_permission::{basename, literal_words, shell_words};
use serde_json::Value;
use std::path::{Component, Path};

const UNREADABLE: &str = "a comment this check cannot read: post it as the whole call, one gh command with no pipe, redirect or expansion, the body in single quotes or in a file under the state directory's handoffs/";

/// Why the call may not post its comment, or None for a clean one and for any other call. The
/// reason names the kind of a leak, never its text.
pub fn refusal(payload: &Value) -> Option<String> {
    let tool = payload["tool_name"].as_str().unwrap_or_default();
    if tool.starts_with("mcp__") {
        let mut texts = Vec::new();
        bodies(&payload["tool_input"], false, &mut texts);
        return texts.iter().find_map(|text| leak(text));
    }
    if tool != "Bash" {
        return None;
    }
    let command = payload["tool_input"]["command"].as_str()?;
    let joined = command.replace("\\\n", " ");
    let words = shell_words(&joined.replace('\n', " ; "))?;
    let separator = |word: &String| word.chars().all(|c| "();<>|&".contains(c));
    words
        .split(separator)
        .find(|segment| after_gh(segment).is_some_and(posts_comment))?;
    let Some(words) = literal_words(joined.trim_matches([' ', '\t', '\n'])) else {
        return Some(UNREADABLE.to_owned());
    };
    let Some(args) = after_gh(&words) else {
        return Some(UNREADABLE.to_owned());
    };
    let cwd = payload["cwd"].as_str().unwrap_or(".");
    let (texts, files) = read_apart(args);
    texts.iter().find_map(|text| leak(text)).or_else(|| {
        files.iter().find_map(|file| match handoff(cwd, file) {
            Some(text) => leak(&text),
            None => Some("a comment read from a file that is not under the state directory's handoffs/: write it there, or pass it inline".to_owned()),
        })
    })
}

fn leak(text: &str) -> Option<String> {
    leak_kind(text).map(|kind| {
        format!("a comment holding a {kind}: post it without (a home path can be written ~/...)")
    })
}

/// The strings an MCP input holds under a `body` or `comment` key, at any depth.
fn bodies<'a>(value: &'a Value, under: bool, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) if under => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| bodies(item, under, out)),
        Value::Object(map) => map.iter().for_each(|(key, item)| {
            bodies(item, under || key == "body" || key == "comment", out);
        }),
        _ => {}
    }
}

fn after_gh(words: &[String]) -> Option<&[String]> {
    let at = words
        .iter()
        .position(|word| basename(word).eq_ignore_ascii_case("gh"))?;
    Some(&words[at + 1..])
}

/// Whether gh's arguments post a comment, a review or a thread reply.
fn posts_comment(args: &[String]) -> bool {
    let after = |group: &str, verbs: &[&str]| {
        args.iter()
            .position(|word| word == group)
            .is_some_and(|at| args[at + 1..].iter().any(|w| verbs.contains(&w.as_str())))
    };
    let closes_with_comment = || {
        (after("issue", &["close", "reopen"]) || after("pr", &["close", "reopen"]))
            && args
                .iter()
                .any(|word| word.starts_with("-c") || word.starts_with("--comment"))
    };
    let api = || {
        let text = args.join(" ").to_ascii_lowercase();
        args.iter().any(|word| word == "api")
            && ["comment", "repl", "review"]
                .iter()
                .any(|name| text.contains(name))
            && (text.contains("body=") || text.contains("mutation") || text.contains("--input"))
    };
    after("issue", &["comment"])
        || after("pr", &["comment", "review"])
        || closes_with_comment()
        || api()
}

/// The arguments as text to scan, and the files gh would read the comment from: `--body-file`
/// and `-F`, and under `api` also `--input` and a `key=@file` field.
fn read_apart(args: &[String]) -> (Vec<&str>, Vec<&str>) {
    let api = args.iter().any(|word| word == "api");
    let (mut texts, mut files) = (Vec::new(), Vec::new());
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let file_option = if api { "--input" } else { "--body-file" };
        let value = if arg == file_option || (!api && arg == "-F") {
            files.extend(args.next());
            continue;
        } else if let Some(file) = arg
            .strip_prefix(file_option)
            .and_then(|rest| rest.strip_prefix('='))
            .or_else(|| arg.strip_prefix("-F").filter(|_| !api))
        {
            files.push(file);
            continue;
        } else if !api {
            None
        } else if arg == "-F" || arg == "--field" {
            args.next()
        } else {
            arg.strip_prefix("--field=")
                .or_else(|| arg.strip_prefix("-F"))
        };
        match value {
            Some(field) => match field.split_once("=@") {
                Some((_, file)) => files.push(file),
                None => texts.push(field),
            },
            None => texts.push(arg),
        }
    }
    (texts, files)
}

/// The text of `file`, if it is an existing file under `handoffs/`, links followed.
fn handoff(cwd: &str, file: &str) -> Option<String> {
    let path = Path::new(file);
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let handoffs = agent_work(cwd)?.join("handoffs").canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    // A regular file only: reading a FIFO would hang the hook.
    (path.starts_with(handoffs) && path.is_file())
        .then(|| std::fs::read(path).ok())?
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}
