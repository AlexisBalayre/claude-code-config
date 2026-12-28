//! The check of `worker-secrets` on what a worker posts as a comment: no home path, email or
//! token. It reads the command's text, so it guards a habit and is no boundary.

use crate::audit::leak_kind;
use crate::common::{agent_work, project_dir, Config};
use crate::worker_permission::{basename, literal_words, shell_tokens};

use serde_json::Value;
use std::path::Path;

const UNREADABLE: &str = "a comment this check cannot read: post it as the whole call, one gh command with no pipe, redirect or expansion, and no backslash or brace outside quotes (quote '{owner}/{repo}'), the body in single quotes or, when it holds an apostrophe, in a file named by its full path under the state directory's handoffs/";

/// The verbs of `gh issue` and `gh pr`.
const VERBS: &str = "checkout checks close comment create delete develop diff edit list lock merge pin ready reopen review status transfer unlock unpin update-branch view";

/// Why the call may not post its comment, or None for a clean one and for any other call. The
/// reason names the kind of a leak, never its text.
pub fn refusal(payload: &Value) -> Option<String> {
    let tool = payload["tool_name"].as_str().unwrap_or_default();
    if tool.starts_with("mcp__") {
        // The tracker's write keys count too, all but the first, which names the ticket.
        let own = Config::load_main(project_dir()).get("WORKER_TRACKER_OWN_KEYS");
        let keys: Vec<&str> = own
            .split_whitespace()
            .skip(1)
            .chain(["body", "comment"])
            .collect();
        let mut texts = Vec::new();
        bodies(&payload["tool_input"], &keys, false, &mut texts);
        return texts.iter().find_map(|text| leak(text));
    }
    if tool != "Bash" {
        return None;
    }
    let command = payload["tool_input"]["command"].as_str()?;
    let joined = command.replace("\\\n", " ");
    // `shell_tokens` opens no `$(` or backtick inside double quotes, and `runs_comment` leaves out
    // what a `<(` or a `>(` holds after `gh`.
    let code = without_quoted_heredocs(&joined);
    let substituted = code
        .match_indices('(')
        .filter(|(at, _)| code[..*at].ends_with(['$', '<', '>']))
        .map(|(at, _)| substitution(&code[at + 1..]))
        .chain(backticked(&code));
    if !std::iter::once(joined.as_str())
        .chain(substituted)
        .any(runs_comment)
    {
        return None;
    }
    let words = literal_words(joined.trim_matches([' ', '\t', '\n']));
    let Some(args) = words.as_deref().and_then(after_gh) else {
        return Some(UNREADABLE.to_owned());
    };
    let args = unclustered(args);
    let (texts, files) = read_apart(&args);
    texts.iter().find_map(|text| leak(text)).or_else(|| {
        files.iter().find_map(|file| match handoff(file) {
            Some(text) => leak(&text),
            None => Some("a comment read from a file that does not exist or is not named by its full path under the state directory's handoffs/: write it there, or pass it inline".to_owned()),
        })
    })
}

fn leak(text: &str) -> Option<String> {
    leak_kind(text).map(|kind| {
        let article = if kind == "email" { "an" } else { "a" };
        format!(
            "a comment holding {article} {kind}: post it without (a home path can be written ~/...)"
        )
    })
}

/// Whether a `gh` command of `text` posts a comment. Only a separator ends one, or the `)` of a
/// parenthesis opened before `gh`: a redirect does not, and what a later parenthesis holds is left
/// out, as is a redirect's target. In text that cannot be split, every `gh` among its bare words
/// counts.
fn runs_comment(text: &str) -> bool {
    let text = text.replace('\n', " ; ");
    let posts = |words: &[String]| after_gh(words).is_some_and(posts_comment);
    let Some(tokens) = shell_tokens(&text) else {
        let words: Vec<String> = text
            .split(|c: char| c.is_whitespace() || "();<>|&\"'`".contains(c))
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect();
        return (0..words.len()).any(|at| posts(&words[at..]));
    };
    let (mut words, mut open, mut target) = (Vec::new(), 0, false);
    for (token, operator) in tokens {
        if !operator {
            if !std::mem::take(&mut target) && open == 0 {
                words.push(token);
            }
            continue;
        }
        // The `&` of `2>&1` and the `|` of `>|` belong to the redirect, `&&` and `||` never do.
        let redirect = token.contains(['<', '>']);
        // Only an output's target: a here-string or an input may hold the mutation.
        target = token.contains('>') && !token.ends_with(['(', ')']);
        let separates = !redirect || token.contains("&&") || token.contains("||");
        for c in token.chars() {
            let ends = match c {
                '(' if after_gh(&words).is_some() => {
                    open += 1;
                    false
                }
                ')' if open > 0 => {
                    open -= 1;
                    false
                }
                ')' => after_gh(&words).is_some(),
                ';' => open == 0,
                '&' | '|' => open == 0 && separates,
                _ => false,
            };
            if ends {
                if posts(&words) {
                    return true;
                }
                words.clear();
            }
        }
    }
    posts(&words)
}

/// The command without the body of each heredoc whose delimiter is quoted: the shell expands
/// nothing there, so a commit message may name a `gh` call. A heredoc that never ends hides
/// nothing, and a delimiter followed by more of a word, as in `"<<'EOF'"`, opens none.
fn without_quoted_heredocs(command: &str) -> String {
    let (mut until, mut code, mut body) = (None, Vec::new(), Vec::new());
    for line in command.split('\n') {
        if let Some(word) = until {
            if line.trim_start_matches('\t') == word {
                until = None;
                body.clear();
            } else {
                body.push(line);
            }
            continue;
        }
        until = line.split_once("<<").and_then(|(_, rest)| {
            let rest = rest.trim_start_matches('-').trim_start();
            let quote = rest.chars().next().filter(|c| "'\"".contains(*c))?;
            let (word, after) = rest[1..].split_once(quote)?;
            let ends = |c: char| c.is_whitespace() || ")|;&<>".contains(c);
            (after.is_empty() || after.starts_with(ends)).then_some(word)
        });
        code.push(line);
    }
    code.append(&mut body);
    code.join("\n")
}

/// What each pair of backticks holds, those in single quotes or escaped apart.
fn backticked(command: &str) -> Vec<&str> {
    let (mut quote, mut escaped, mut ticks) = (None, false, Vec::new());
    for (at, c) in command.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => escaped = true,
            (_, '`') => ticks.push(at),
            (None, '\'' | '"') => quote = Some(c),
            _ => {}
        }
    }
    ticks
        .chunks_exact(2)
        .map(|pair| &command[pair[0] + 1..pair[1]])
        .collect()
}

/// What follows a `$(`, up to its own `)`, quotes read; all of it when none closes.
fn substitution(rest: &str) -> &str {
    let (mut depth, mut quote, mut escaped) = (0, None, false);
    for (at, c) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => escaped = true,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') if depth == 0 => return &rest[..at],
            (None, ')') => depth -= 1,
            _ => {}
        }
    }
    rest
}

/// The arguments with each cluster of short options spelt apart, as gh reads it: `-dc` is `-d -c`.
fn unclustered(args: &[String]) -> Vec<String> {
    let has = |name: &str| args.iter().any(|word| word == name);
    // The options that take no value, by command.
    let flags = match (has("api"), has("review")) {
        (true, _) => "i",
        (_, true) => "acr",
        _ => "dew",
    };
    let mut apart = Vec::new();
    for arg in args {
        match arg.strip_prefix('-').filter(|rest| !rest.starts_with('-')) {
            Some(mut rest) => {
                while rest.len() > 1 && rest.starts_with(|c| flags.contains(c)) {
                    apart.push(format!("-{}", &rest[..1]));
                    rest = &rest[1..];
                }
                apart.push(format!("-{rest}"));
            }
            None => apart.push(arg.clone()),
        }
    }
    apart
}

/// The strings an MCP input holds under one of `keys`, at any depth.
fn bodies<'a>(value: &'a Value, keys: &[&str], under: bool, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) if under => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| bodies(item, keys, under, out)),
        Value::Object(map) => map.iter().for_each(|(key, item)| {
            bodies(item, keys, under || keys.contains(&key.as_str()), out);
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
    let args = &unclustered(args);
    // The verb is the first one gh knows after the group, so a label named `review` is none.
    let after = |group: &str, verbs: &[&str]| {
        args.iter()
            .position(|word| word == group)
            .and_then(|at| {
                args[at + 1..]
                    .iter()
                    .find(|word| VERBS.split(' ').any(|verb| verb == *word))
            })
            .is_some_and(|verb| verbs.contains(&verb.as_str()))
    };
    let closes_with_comment = || {
        (after("issue", &["close", "reopen"]) || after("pr", &["close", "reopen"]))
            && args
                .iter()
                .any(|word| word.starts_with("-c") || word.starts_with("--comment"))
    };
    // Over REST any field publishes, under whatever key; a graphql read has fields too.
    let api = || {
        let text = args.join(" ").to_ascii_lowercase();
        let graphql = args.iter().any(|word| word == "graphql");
        let writes = if graphql {
            text.contains("mutation")
        } else {
            args.iter().any(|word| {
                ["-f", "-F", "--field", "--raw-field", "--input"]
                    .iter()
                    .any(|option| word.starts_with(option))
            })
        };
        let named = ["comment", "repl", "review"]
            .iter()
            .any(|name| text.contains(name));
        // A graphql body in a file may hold any mutation, whatever the file is called.
        args.iter().any(|word| word == "api")
            && (writes && named || graphql && text.contains("--input"))
    };
    after("issue", &["comment"])
        || after("pr", &["comment", "review"])
        || closes_with_comment()
        || api()
}

/// The arguments as text to scan, and the files gh would read the comment from: `--body-file`
/// and `-F`; under `api`, `--input` and a `-F`/`--field` `key=@file` instead.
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
            None => {
                texts.push(arg);
                // A value glued to its option, `-b/x`, starts a word of its own.
                if arg.starts_with('-') && !arg.starts_with("--") {
                    texts.extend(arg.get(2..));
                }
            }
        }
    }
    (texts, files)
}

/// The text of `file`, if it is an existing file under `handoffs/`, links followed.
fn handoff(file: &str) -> Option<String> {
    let path = Path::new(file);
    if !path.is_absolute() {
        return None;
    }
    let handoffs = agent_work(project_dir())?
        .join("handoffs")
        .canonicalize()
        .ok()?;
    let path = path.canonicalize().ok()?;
    // A regular file only: reading a FIFO would hang the hook.
    (path.starts_with(handoffs) && path.is_file())
        .then(|| std::fs::read(path).ok())?
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}
