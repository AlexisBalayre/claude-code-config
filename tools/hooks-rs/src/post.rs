//! `post <gh args>`: run `gh` as the GitHub App's bot, for the lead's comments, issues and PRs.

use crate::app_token::{app_id, token, RENEWER, USE_WITHIN};
use crate::common::{agent_work, pin_repository, pinned, Config};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{exit, Command};

/// The GraphQL mutations that write an issue, a PR or a comment. Resolving a thread and marking
/// a PR ready stay under the user's login.
const MUTATIONS: &str = "createissue updateissue closeissue reopenissue deleteissue addcomment \
    updateissuecomment deleteissuecomment createpullrequest updatepullrequest closepullrequest \
    reopenpullrequest addpullrequestreview addpullrequestreviewcomment addpullrequestreviewthread \
    addpullrequestreviewthreadreply submitpullrequestreview updatepullrequestreview \
    updatepullrequestreviewcomment dismisspullrequestreview";
/// GraphQL's merge and queue mutations.
const MERGES: &str = "mergepullrequest mergebranch enqueuepullrequest \
    enablepullrequestautomerge disablepullrequestautomerge";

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

/// Whether `body` asks for the paid review.
pub(crate) fn review_ask(body: &str) -> bool {
    matches!(body, "@claude review" | "@claude review full")
}

/// Whether the `gh pr comment` of `words` only asks for the paid review, which counts from a
/// person alone.
fn asks_review(words: &[String]) -> bool {
    let mut bodies = 0;
    let mut words = words.iter().skip_while(|word| *word != "comment").skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "-R" | "--repo" => {
                words.next();
            }
            "-b" | "--body" if words.next().is_some_and(|body| review_ask(body)) => bodies += 1,
            word if word.strip_prefix("--body=").is_some_and(review_ask) => bodies += 1,
            word if word.starts_with("--repo=") || word.bytes().all(|c| c.is_ascii_digit()) => {}
            _ => return false,
        }
    }
    bodies == 1
}

/// The arguments of a `gh api` call by role, so no value is read as a flag or an endpoint.
#[derive(Default)]
struct Api<'a> {
    method: Option<&'a str>,
    /// The words that are no flag or flag's value: the endpoint among them.
    plain: Vec<&'a str>,
    /// Each field flag's `key=value`.
    fields: Vec<&'a str>,
    input: bool,
}

fn api(words: &[String]) -> Api<'_> {
    let mut call = Api::default();
    let mut rest = words.iter().map(String::as_str);
    while let Some(word) = rest.next() {
        // The flag, by its long name or its letter, and the value it holds or the next word.
        let (flag, value) = if let Some(long) = word.strip_prefix("--") {
            match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None if "method field raw-field input header jq template preview hostname cache repo"
                    .split(' ')
                    .any(|name| name == long) =>
                {
                    (long, rest.next())
                }
                None => continue,
            }
        } else if let Some(flags) = word.strip_prefix('-') {
            let Some(at) = flags.find(['X', 'f', 'F', 'H', 'q', 't', 'p', 'R']) else {
                continue;
            };
            // `-XPUT`, `-iXPUT` and `-f=a=b` hold their value.
            let held = &flags[at + 1..];
            let held = held.strip_prefix('=').unwrap_or(held);
            let value = Some(held).filter(|held| !held.is_empty());
            (&flags[at..=at], value.or_else(|| rest.next()))
        } else {
            call.plain.push(word);
            continue;
        };
        match flag {
            "X" | "method" => call.method = value,
            "f" | "F" | "field" | "raw-field" => call.fields.extend(value),
            "input" => call.input = true,
            _ => {}
        }
    }
    call
}

/// Whether a `query` field of `call` names one of `mutations`, as a whole word.
fn names(call: &Api, mutations: &str) -> bool {
    let queries = call.fields.iter().filter_map(|f| f.strip_prefix("query="));
    queries
        .flat_map(|query| query.split(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
        .any(|word| {
            mutations
                .split_whitespace()
                .any(|name| word.eq_ignore_ascii_case(name))
        })
}

/// Whether the REST `endpoint` writes an issue, a PR or a comment, by its segments.
fn posts_to(endpoint: &str) -> bool {
    let path = endpoint
        .strip_prefix("https://api.github.com")
        .unwrap_or(endpoint);
    let path = path.split('?').next().unwrap_or_default();
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    // One shell variable may hold both the owner and the repository.
    let joint = parts.get(1).is_some_and(|part| part.contains('$'))
        && ["issues", "pulls", "comments", "commits"]
            .iter()
            .any(|resource| parts.get(2) == Some(resource));
    let resource = parts.get(if joint { 2 } else { 3 }..).unwrap_or_default();
    parts.first() == Some(&"repos")
        && match resource {
            ["pulls", _, "merge" | "update-branch"] => false,
            ["issues" | "pulls" | "comments", ..] | ["commits", _, "comments"] => true,
            _ => false,
        }
}

/// Whether the `gh api` call of `words` writes an issue, a PR or a comment.
fn api_writes(words: &[String]) -> bool {
    let call = api(words);
    let sends = !call.fields.is_empty() || call.input;
    if call
        .method
        .map_or(!sends, |method| method.eq_ignore_ascii_case("GET"))
    {
        return false;
    }
    if call.plain.contains(&"graphql") {
        return names(&call, MUTATIONS);
    }
    call.plain.iter().any(|word| posts_to(word))
}

/// The next of `words` that is no flag, nor the value of `-R`.
fn plain<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<&'a str> {
    while let Some(word) = words.next() {
        if matches!(word, "-R" | "--repo") {
            words.next();
        } else if !word.starts_with('-') {
            return Some(word);
        }
    }
    None
}

/// Whether the `gh` call whose arguments start `rest` writes an issue, a PR or a comment, which
/// with the App the lead does through `post`.
pub(crate) fn writes(rest: &[u8]) -> bool {
    let words = words(rest);
    let mut rest = words.iter().map(String::as_str);
    let group = plain(&mut rest).unwrap_or("");
    let sub = plain(&mut rest).unwrap_or("");
    // A sub-command the shell has yet to expand may be any.
    match group {
        "issue" => {
            ["create", "new", "comment", "edit", "close", "reopen"].contains(&sub)
                || sub.contains('$')
        }
        "pr" if sub == "comment" => !asks_review(&words),
        "pr" => {
            ["create", "new", "edit", "review", "close", "reopen"].contains(&sub)
                || sub.contains('$')
        }
        "api" => api_writes(&words),
        _ => false,
    }
}

/// Whether the `gh pr review` of `args` approves: a flag's value is no flag.
fn approves(args: &[String]) -> bool {
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if arg == "--approve" || arg.starts_with("--approve=") {
            return true;
        }
        if matches!(arg, "--body" | "--body-file" | "--repo") {
            args.next();
        } else if let Some(flags) = arg.strip_prefix('-').filter(|f| !f.starts_with('-')) {
            // In `-ab x` the `a` approves; after `b`, `F` or `R` the rest is a value.
            match flags.find(['a', 'b', 'F', 'R']) {
                Some(at) if flags[at..].starts_with('a') => return true,
                Some(at) if at + 1 == flags.len() => {
                    args.next();
                }
                _ => {}
            }
        }
    }
    false
}

/// Why `args` do not run as the bot.
fn refused(args: &[String]) -> Option<&'static str> {
    let mut words = args.iter().map(String::as_str);
    let group = plain(&mut words).unwrap_or("");
    let sub = plain(&mut words);
    if ["auth", "alias", "config", "extension", "ext"].contains(&group) {
        return Some("it can print the token or change gh's setup");
    }
    let (approving, merging) = match (group, sub) {
        ("pr", Some("review")) => (approves(args), false),
        ("pr", Some("merge")) => (false, true),
        ("api", _) => {
            let call = api(args);
            // The event, or a variable that may be it; a REST body only says the word.
            let graphql = call.plain.contains(&"graphql");
            let approving = call.fields.iter().any(|field| {
                field.split_once('=').is_some_and(|(key, value)| match key {
                    "body" if !graphql => false,
                    "query" => value.contains("APPROVE"),
                    _ => value == "APPROVE",
                })
            });
            // REST's merge paths, and GraphQL's mutations.
            let merging = call
                .plain
                .iter()
                .any(|word| word.to_ascii_lowercase().contains("/merge"));
            (approving, merging || names(&call, MERGES))
        }
        _ => (false, false),
    };
    if approving {
        return Some("the bot approves no PR: an approval is the user's own");
    }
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
    let Some(id) = app_id(&Config::load(&main)) else {
        fail("GITHUB_APP_ID is unset, so no App can post: use gh".into())
    };
    let work =
        agent_work(&main).unwrap_or_else(|| fail("no state directory: set AGENT_WORK".into()));
    let token = token(&main, &work, &id, USE_WITHIN).unwrap_or_else(|| {
        fail(format!(
            "the bot's token is stale, missing or for another App or repository; {RENEWER}"
        ))
    });
    // GH_TOKEN outranks the user's login, which `gh` reads from its own configuration.
    let error = Command::new("gh")
        .args(args)
        .envs(pinned())
        .env("GH_TOKEN", token)
        .env_remove("GH_HOST")
        .exec();
    fail(format!("gh: {error}"))
}
