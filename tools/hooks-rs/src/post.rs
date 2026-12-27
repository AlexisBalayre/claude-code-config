//! `post <gh args>`: run `gh` as the GitHub App's bot, for the lead's comments, issues and PRs.

use crate::app_token::{app_id, token, RENEWER, USE_WITHIN};
use crate::common::{agent_work, pin_repository, pinned, Config};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{exit, Command};

/// The GraphQL mutations that write an issue, a PR or a comment. Resolving a thread and marking
/// a PR ready stay under the user's login.
const MUTATIONS: [&str; 13] = [
    "createissue",
    "updateissue",
    "closeissue",
    "reopenissue",
    "deleteissue",
    "addcomment",
    "createpullrequest",
    "updatepullrequest",
    "closepullrequest",
    "reopenpullrequest",
    "addpullrequestreview",
    "submitpullrequestreview",
    "dismisspullrequestreview",
];

/// The words of the call whose arguments start `text`, quotes and escapes read, to the end of
/// its command.
fn words(text: &[u8]) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut bytes = text.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            b' ' | b'\t' => words.extend(word.take()),
            b';' | b'&' | b'|' | b'\n' | b'(' | b')' | b'<' | b'>' => break,
            b'\'' | b'"' => {
                let word = word.get_or_insert_with(Vec::new);
                while let Some(mut quoted) = bytes.next().filter(|&next| next != byte) {
                    if byte == b'"' && quoted == b'\\' {
                        quoted = bytes.next().unwrap_or(quoted);
                    }
                    word.push(quoted);
                }
            }
            b'\\' => word.get_or_insert_with(Vec::new).extend(bytes.next()),
            _ => word.get_or_insert_with(Vec::new).push(byte),
        }
    }
    words.extend(word);
    words
        .iter()
        .map(|word| String::from_utf8_lossy(word).into_owned())
        .collect()
}

/// Whether the `gh pr comment` of `words` only asks for the paid review, which counts from a
/// person alone.
fn asks_review(words: &[String]) -> bool {
    let review = |body: &str| matches!(body, "@claude review" | "@claude review full");
    let mut bodies = 0;
    let mut words = words.iter().skip_while(|word| *word != "comment").skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "-R" | "--repo" => {
                words.next();
            }
            "-b" | "--body" if words.next().is_some_and(|body| review(body)) => bodies += 1,
            word if word.strip_prefix("--body=").is_some_and(review) => bodies += 1,
            word if word.starts_with("--repo=") || word.bytes().all(|c| c.is_ascii_digit()) => {}
            _ => return false,
        }
    }
    bodies == 1
}

/// Whether the `gh api` call of `words` writes an issue, a PR or a comment.
fn api_writes(words: &[String]) -> bool {
    let mut method = None;
    let mut sends = false;
    let mut rest = words.iter().map(String::as_str);
    while let Some(word) = rest.next() {
        if let Some(value) = word.strip_prefix("--method") {
            method = value.strip_prefix('=').or_else(|| rest.next());
        } else if word.starts_with("--") {
            sends |= ["--field", "--raw-field", "--input"]
                .iter()
                .any(|flag| word.starts_with(flag));
        } else if let Some(flags) = word.strip_prefix('-') {
            // `-X PUT`, `-XPUT` and `-iXPUT`; a field flag may hold its value too.
            match flags.find(['X', 'f', 'F']) {
                Some(at) if flags[at..].starts_with('X') => {
                    method = Some(&flags[at + 1..])
                        .filter(|value| !value.is_empty())
                        .or_else(|| rest.next());
                }
                found => sends |= found.is_some(),
            }
        }
    }
    if method.map_or(!sends, |method| method.eq_ignore_ascii_case("GET")) {
        return false;
    }
    if words.iter().any(|word| word == "graphql") {
        let query = words.join(" ").to_ascii_lowercase();
        return MUTATIONS.iter().any(|mutation| query.contains(mutation));
    }
    words.iter().any(|word| {
        let path = word.strip_prefix("https://api.github.com").unwrap_or(word);
        path.trim_start_matches('/').starts_with("repos/")
            && ["/issues", "/pulls", "/comments"]
                .iter()
                .any(|part| path.contains(part))
            && !path.contains("/merge")
    })
}

/// Whether the `gh` call whose arguments start `rest` writes an issue, a PR or a comment, which
/// with the App the lead does through `post`.
pub(crate) fn writes(rest: &[u8]) -> bool {
    let words = words(rest);
    let mut rest = words.iter().map(String::as_str);
    let mut plain = || loop {
        let word = rest.next()?;
        if matches!(word, "-R" | "--repo") {
            rest.next();
        } else if !word.starts_with('-') {
            return Some(word);
        }
    };
    let (group, sub) = (plain().unwrap_or(""), plain().unwrap_or(""));
    // A sub-command the shell has yet to expand may be any.
    match group {
        "issue" => {
            ["create", "new", "comment", "edit", "close"].contains(&sub) || sub.contains('$')
        }
        "pr" if sub == "comment" => !asks_review(&words),
        "pr" => ["create", "new", "edit", "review"].contains(&sub) || sub.contains('$'),
        "api" => api_writes(&words),
        _ => false,
    }
}

/// These print the token, or write the folder or the user's own `gh` setup.
const REFUSED: [&str; 4] = ["auth", "alias", "config", "extension"];

/// Why `args` do not run as the bot.
fn refused(args: &[String]) -> Option<&'static str> {
    let mut words = args.iter().map(String::as_str);
    let mut plain = || loop {
        let word = words.next()?;
        if matches!(word, "-R" | "--repo") {
            words.next();
        } else if !word.starts_with('-') {
            return Some(word);
        }
    };
    let (group, sub) = (plain().unwrap_or(""), plain());
    if REFUSED.contains(&group) || group == "ext" {
        return Some("it can print the token or change gh's setup");
    }
    let approves = |arg: &String| {
        arg == "--approve"
            || arg.starts_with("--approve=")
            || arg.starts_with('-') && !arg.starts_with("--") && arg.contains('a')
    };
    // REST's merge paths, and GraphQL's merge and queue mutations.
    let merges = |arg: &String| {
        let arg = arg.to_ascii_lowercase();
        [
            "/merge",
            "mergepullrequest",
            "mergebranch",
            "automerge",
            "enqueuepullrequest",
        ]
        .iter()
        .any(|part| arg.contains(part))
    };
    let approving = match (group, sub) {
        ("pr", Some("review")) => args.iter().any(approves),
        ("api", _) => args.iter().any(|arg| arg.contains("APPROVE")),
        _ => false,
    };
    if approving {
        return Some("the bot approves no PR: an approval is the user's own");
    }
    let merging = match group {
        "pr" => sub == Some("merge"),
        "api" => args.iter().any(merges),
        _ => false,
    };
    merging.then_some("the bot merges nothing: a merge uses the user's login")
}

pub fn run(args: &[String]) {
    let fail = |message: String| -> ! {
        eprintln!("post: {message}");
        exit(2)
    };
    if args.is_empty() {
        fail("usage: claude-hooks post <gh args>".into())
    }
    if let Some(why) = refused(args) {
        fail(format!("refused, as {why}"))
    }
    pin_repository("post");
    let main =
        Config::main_checkout(Path::new(".")).unwrap_or_else(|| fail("not in a repository".into()));
    if app_id(&Config::load(&main)).is_none() {
        fail("GITHUB_APP_ID is unset, so no App can post: use gh".into())
    }
    let work =
        agent_work(&main).unwrap_or_else(|| fail("no state directory: set AGENT_WORK".into()));
    let token = token(&work, USE_WITHIN)
        .unwrap_or_else(|| fail(format!("the bot's token is stale or missing; {RENEWER}")));
    // GH_TOKEN outranks the user's login, which `gh` reads from its own configuration.
    let error = Command::new("gh")
        .args(args)
        .envs(pinned())
        .env("GH_TOKEN", token)
        .env_remove("GH_HOST")
        .exec();
    fail(format!("gh: {error}"))
}
