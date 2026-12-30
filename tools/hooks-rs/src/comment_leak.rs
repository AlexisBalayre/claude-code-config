//! The check of `worker-secrets` on what a worker posts as a comment: no home path, email or
//! token. It reads the command's text, so it guards a habit and is no boundary.

use crate::audit::leak_kind;
use crate::common::{agent_work, project_dir, Config};
use crate::worker_permission::{basename, is_shell, literal_words, shell_tokens};
use crate::worker_reads;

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
    if posts_nothing(command) {
        return None;
    }
    let joined = command.replace("\\\n", " ");
    // A search is exempt only where the read parser takes the whole call: no function or
    // variable then stands for its words, and its redirects go nowhere.
    let exempt = worker_reads::parse(&joined).is_some();
    if with_substitutions(&joined).any(|text| posts_through_a_shell(text, exempt)) {
        return Some(UNREADABLE.to_owned());
    }
    if !reads_as_posting(&joined) {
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

/// Whether every command of the call is one known to run none of its text: a known read, a
/// stage, a commit, or `gh pr|issue create|edit|view`. Heredocs that only hold data are folded
/// away first; any other one, an expansion or a redirect keeps the call from reading as plain.
fn posts_nothing(command: &str) -> bool {
    let Some((folded, writes)) = fold_heredocs(command) else {
        return false;
    };
    worker_reads::parse(&folded).is_some_and(|commands| {
        commands.iter().all(|words| {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            match words.as_slice() {
                // A file written here could be a hook or a config that git, which gh runs
                // too, then runs.
                ["git" | "gh", ..] if writes => false,
                words => names_no_comment(words) || worker_reads::reads_stages_or_commits(words),
            }
        })
    })
}

fn names_no_comment(words: &[&str]) -> bool {
    matches!(
        words,
        ["gh", "pr" | "issue", "create" | "edit" | "view", ..]
    )
}

/// The call with the body of each heredoc that only holds data dropped, and whether one is
/// written to a file. Two shapes fold: `"$(cat <<W` ... `W` and `)"`, as a value of `git commit`
/// or `gh pr|issue create|edit`, and a heredoc whose opener line ends at its delimiter or at a
/// plain `>` or `>>` path of a `cat`. An unquoted delimiter folds only a body that expands
/// nothing. Text before an opener must read as plain, so no quoted or commented `<<` opens one.
fn fold_heredocs(command: &str) -> Option<(String, bool)> {
    let (mut folded, mut rest, mut writes) = (String::new(), command, false);
    while let Some(at) = rest.find("<<") {
        let (head, tail) = (&rest[..at], &rest[at + 2..]);
        match fold(&folded, head, tail) {
            Some((kept, after, to_file)) => {
                folded.push_str(&kept);
                rest = after;
                writes |= to_file;
            }
            None => {
                folded.push_str(&rest[..at + 2]);
                rest = tail;
            }
        }
    }
    folded.push_str(rest);
    Some((folded, writes))
}

/// The heredoc opened between `head` and `tail`: what stands for it and `head`, the text after
/// it, and whether it is written to a file.
fn fold<'a>(before: &str, head: &str, tail: &'a str) -> Option<(String, &'a str, bool)> {
    let tail = tail.trim_start_matches([' ', '\t']);
    let (opener, body) = tail.split_once('\n')?;
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let (word, quoted, after_word) =
        if let Some(quote) = opener.chars().next().filter(|c| "'\"".contains(*c)) {
            let (word, after) = opener[1..].split_once(quote)?;
            (word, true, after)
        } else {
            let bare = opener.strip_prefix('\\').unwrap_or(opener);
            let end = bare.find(|c| !plain(c)).unwrap_or(bare.len());
            (&bare[..end], bare.len() < opener.len(), &bare[end..])
        };
    if !word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') || !word.chars().all(plain)
    {
        return None;
    }
    // The terminator is the first line that is the delimiter and nothing else.
    let mut start = 0;
    let end = loop {
        let line = body[start..].split('\n').next()?;
        if line == word {
            break start;
        }
        start += line.len() + 1;
        if start > body.len() {
            return None;
        }
    };
    let (text, after) = (&body[..end], &body[end + word.len()..]);
    if !quoted && text.contains(['$', '`', '\\']) {
        return None;
    }
    let last_command = |line: &str| worker_reads::parse(&format!("{before}{line}"))?.pop();
    if let Some(head) = head.strip_suffix("\"$(cat ") {
        // Inside `$(`, bash can end the body at a line that only starts with the delimiter.
        let early = text.lines().any(|line| line.starts_with(word));
        let after = after.strip_prefix("\n)\"")?;
        let kept = format!("{head}x");
        let command = last_command(&kept)?;
        let words: Vec<&str> = command.iter().map(String::as_str).collect();
        let takes_text = matches!(words.as_slice(), ["git", "commit", ..])
            || matches!(
                words.as_slice(),
                ["gh", "pr" | "issue", "create" | "edit", ..]
            );
        return (!early && pairs_up(text) && after_word.is_empty() && takes_text)
            .then_some((kept, after, false));
    }
    let (head, target) = match redirected(head) {
        Some(head) => (head, true),
        None => (head, false),
    };
    let after_word = after_word.trim_matches([' ', '\t']);
    let to_file = match after_word.strip_prefix('>') {
        Some(path) if !target && is_path(path.strip_prefix('>').unwrap_or(path)) => true,
        _ if after_word.is_empty() => target,
        _ => return None,
    };
    let command = last_command(&format!("{head} x"))?;
    // zsh writes a bare redirect's input out through `cat`, so a heredoc needs a command.
    (command.len() > 1 && (!to_file || command[0] == "cat"))
        .then(|| (head.to_owned(), after, to_file))
}

/// Whether bash 3.2 ends a `$(` around this heredoc body where the call ends it: it reads the
/// body for that `)`, quotes included. So quotes and parentheses must pair up, with nothing that
/// makes it read them another way.
fn pairs_up(body: &str) -> bool {
    let (mut quote, mut depth, mut last) = (None, 0_usize, '\n');
    for (at, c) in body.char_indices() {
        match (quote, c) {
            (_, '\\') => return false,
            (_, '(' | '{' | '[') | (None, '\'' | '"') if last == '$' => return false,
            (Some('"'), '`') => return false,
            (Some(open), _) if c == open => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"' | '`') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') if depth == 0 => return false,
            (None, ')') => depth -= 1,
            (None, '#') if last.is_whitespace() || ";&|<>".contains(last) => {
                let rest = body[at..].lines().next().unwrap_or_default();
                if rest.contains(['\'', '"', '`', '(', ')']) {
                    return false;
                }
            }
            (None, _) => {}
        }
        last = c;
    }
    quote.is_none() && depth == 0
}

/// `head` without the plain `> path` or `>> path` it ends on.
fn redirected(head: &str) -> Option<&str> {
    let head = head.trim_end_matches([' ', '\t']);
    let at = head.rfind([' ', '\t', '>'])?;
    let (start, path) = head.split_at(at + 1);
    let start = start.trim_end_matches([' ', '\t']).strip_suffix('>')?;
    let start = start.strip_suffix('>').unwrap_or(start);
    (is_path(path) && start.ends_with([' ', '\t'])).then_some(start)
}

fn is_path(text: &str) -> bool {
    let text = text.trim_matches([' ', '\t']);
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./-".contains(c))
}

/// Whether a call that runs a string as commands, through a shell, `eval` or `trap`, posts a
/// comment in one: the quoting is read off what reaches it, and that text is read again until it
/// stops changing.
fn posts_through_a_shell(command: &str, mut exempt: bool) -> bool {
    let mut text = command.to_owned();
    loop {
        let plain = text.replace('\n', " ; ").replace("$'", "'");
        let Some(tokens) = shell_tokens(&plain) else {
            return false;
        };
        let next = reaching_a_shell(&tokens, exempt);
        if next.is_empty() {
            return false;
        }
        if reads_as_posting(&next) {
            return true;
        }
        if next == text {
            return false;
        }
        // Only the first reading is of words as written.
        (text, exempt) = (next, false);
    }
}

/// The words of each command from the one that runs a string on, and all that stands before a
/// command a pipe feeds. A `gh` command runs none of its words, a repository named `fish`
/// included, and neither does a search where `exempt` says so.
fn reaching_a_shell(tokens: &[(String, bool)], exempt: bool) -> String {
    // A word with a blank in it is a quoted text, such as a body ending in `/bin/sh`.
    let runs_text = |(word, operator): &(String, bool)| {
        !operator
            && !word.contains(char::is_whitespace)
            && (is_shell(word) || matches!(word.as_str(), "eval" | "trap" | "$SHELL" | "${SHELL}"))
    };
    let mut kept = vec![false; tokens.len()];
    let (mut start, mut piped) = (0, false);
    for end in 0..=tokens.len() {
        let pipes = match tokens.get(end) {
            None => false,
            Some((_, false)) => continue,
            Some((token, true)) => {
                let either = token.contains("||");
                // The `&` of `2>&1` and the `|` of `>|` belong to the redirect.
                let glued = token.contains(';') || token.starts_with('|') || token.contains("&<");
                if token.contains(['<', '>']) && !either && !token.contains("&&") && !glued {
                    continue;
                }
                if !token.contains([';', '&', '|']) {
                    continue;
                }
                token.contains('|') && !either
            }
        };
        let command = &tokens[start..end];
        let first = command.iter().position(|(_, operator)| !operator);
        // After a redirect, the first word is its target and not the command.
        let target = first
            .and_then(|at| (start + at).checked_sub(1))
            .is_some_and(|before| tokens[before].0.contains(['<', '>']));
        let runs_nothing = exempt && only_searches(command);
        if first.is_some_and(|at| target || command[at].0 != "gh" && !runs_nothing) {
            if let Some(at) = command.iter().position(runs_text) {
                kept[start + at..end].fill(true);
                if piped {
                    kept[..start + at].fill(true);
                }
            }
        }
        // A `;` or a `)` alone after a `|` leaves the pipe open.
        piped = pipes || piped && first.is_none();
        start = end + 1;
    }
    let (mut words, mut last) = (Vec::new(), None);
    for (at, (token, operator)) in tokens.iter().enumerate() {
        if kept[at] {
            if last.is_some_and(|last| last + 1 != at) {
                words.push(";");
            }
            // A `|>` feeds the next command as a `|` does.
            words.push(if *operator && token.starts_with("|>") {
                "|"
            } else {
                token
            });
            last = Some(at);
        }
    }
    words.join(" ")
}

/// Whether the command is a `grep` or `rg` that runs no program on the call's text.
fn only_searches(command: &[(String, bool)]) -> bool {
    let words: Vec<&str> = command
        .iter()
        .filter(|(_, operator)| !operator)
        .map(|(word, _)| word.as_str())
        .collect();
    match words.as_slice() {
        ["rg", args @ ..] => !args.iter().any(|arg| arg.starts_with("--pre")),
        ["grep" | "egrep" | "fgrep", ..] => worker_reads::read_only(&words),
        _ => false,
    }
}

/// Whether a command of the text, or of a substitution it holds, posts a comment.
/// `shell_tokens` opens no `$(` or backtick inside double quotes, and `runs_comment` reads no
/// `<(` or `>(` there.
fn reads_as_posting(text: &str) -> bool {
    with_substitutions(text).any(runs_comment)
}

/// The text, then what each substitution in it holds.
fn with_substitutions(text: &str) -> impl Iterator<Item = &str> {
    let substituted = text
        .match_indices('(')
        .filter(|(at, _)| text[..*at].ends_with(['$', '<', '>']))
        .map(|(at, _)| substitution(&text[at + 1..]))
        .chain(backticked(text));
    std::iter::once(text).chain(substituted)
}

/// Whether a `gh` command of `text` posts a comment. Only a separator ends one, or the `)` of a
/// parenthesis opened before `gh`: a redirect does not, and neither does its target. What a later
/// parenthesis holds is read as commands of its own, whether it closes or not. In text that cannot
/// be split, every `gh` among its bare words counts.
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
    // `outer` holds the words of each command that a parenthesis after its `gh` set aside.
    let (mut words, mut outer, mut target) = (Vec::new(), Vec::new(), false);
    for (token, operator) in tokens {
        if !operator {
            if !std::mem::take(&mut target) {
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
                '(' if !outer.is_empty() || after_gh(&words).is_some() => {
                    outer.push(std::mem::take(&mut words));
                    false
                }
                ')' if !outer.is_empty() => {
                    if posts(&words) {
                        return true;
                    }
                    words = outer.pop().unwrap_or_default();
                    false
                }
                ')' => after_gh(&words).is_some(),
                ';' => true,
                '&' | '|' => separates,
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
    outer.push(words);
    outer.iter().any(|words| posts(words))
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
            arg.strip_prefix("--field=").or_else(|| {
                // gh drops a `=` glued to a short option: `-F=a=@f` is the field `a=@f`.
                let value = arg.strip_prefix("-F")?;
                Some(value.strip_prefix('=').unwrap_or(value))
            })
        };
        match value {
            // gh reads a file only for a value that opens with `@`.
            Some(field) => match field.split_once('=') {
                Some((_, value)) if value.starts_with('@') => files.push(&value[1..]),
                _ => texts.push(field),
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
