use crate::common::{agent_work, append_inbox, git, grep, payload, project_dir, Config};
use crate::push_gate::{gh_listed, is_word, planned, push_url, remapped};
use crate::unreviewed_script::{reviewed_skill, unreviewed_script};
use crate::worker_expand::loops;
use crate::worker_reads::{known_reads, own_repository, read_only, status_append, Roots};
use regex_lite::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::exit;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long a request waits for its grant, and a grant for the worker's retry.
const WINDOW: Duration = Duration::from_secs(30 * 60);

const PUSH_SHAPE: &str = "a push is tied to HEAD only as the whole call, git push [-u|--set-upstream] <remote> <checked-out branch>, with no &&, cd, -C, path or env prefix, alias, refspec or other branch";

/// Set for a call made inside a subagent, which each refusal made from then on tells to report
/// back.
static SUBAGENT: AtomicBool = AtomicBool::new(false);

/// The sentence a subagent's refusal ends with once `SUBAGENT` is set, empty for the main session.
fn report_back() -> &'static str {
    if SUBAGENT.load(Ordering::Relaxed) {
        " This call is a subagent's: do not ask the lead for it. Use an allowed form, or report the refused call back to the session that started you."
    } else {
        ""
    }
}

/// The calls that need no one's go, as the refusals name them.
const STANDING: &str = "a gh issue call naming the repository with -R, to read any issue there, or to comment on or edit the own with an inline body; a lone push of the own branch; known reads; a status line in the own handoff";

// Exit 2 is no decision on a PermissionRequest hook, and a worker session denies an undecided
// call without telling the worker why, so every refusal is a printed deny.
fn decide(decision: Value) -> ! {
    println!(
        "{}",
        json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}})
    );
    exit(0)
}

fn allow() -> ! {
    decide(json!({"behavior": "allow"}))
}

fn deny(message: &str) -> ! {
    let report = report_back();
    decide(json!({"behavior": "deny", "message": format!("worker-permission: {message}{report}")}))
}

/// Ask the main session to hand a call of the user's own to the lead. A subagent's refusal
/// says to report back instead.
fn hand_over(what: &str) -> String {
    if SUBAGENT.load(Ordering::Relaxed) {
        String::new()
    } else {
        format!(" Give the lead the exact {what} for the user.")
    }
}

/// The head of a refusal: the rule that matched, and the part of the call it matched.
// The segment is the worker's own text, so it is escaped like every text of the call, and cut
// from its middle: a match of the merge words can run across the whole input.
fn named(rule: &str, segment: &str) -> String {
    let mut shown = ascii(segment);
    if shown.len() > 200 {
        // Where each character's text ends, so that neither cut splits an escape.
        let ends: Vec<usize> = segment
            .chars()
            .scan(0, |end, c| {
                *end += ascii(c.encode_utf8(&mut [0; 4])).len();
                Some(*end)
            })
            .collect();
        let head = ends.iter().rfind(|end| **end <= 98).map_or(0, |end| *end);
        let tail = ends
            .iter()
            .find(|end| **end >= shown.len() - 99)
            .map_or(shown.len(), |end| *end);
        shown = format!("{}...{}", &shown[..head], &shown[tail..]);
    }
    format!("rule: {rule}; segment: {shown}")
}

/// The issue in a worker name `<handle>-<issue>`, or None for any other name. An issue that is
/// not a number, such as `ENG-12`, is another tracker's: `worker-launch` alone holds it to
/// `TRACKER_ID_PATTERN`.
// The name is also a tmux window target, where `:` and `.` would parse as separators.
pub(crate) fn issue_of(name: &str) -> Option<&str> {
    let (handle, issue) = name.split_once('-')?;
    let mut letters = handle.bytes();
    (letters.next()?.is_ascii_lowercase()
        && letters.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && leading_issue(issue) == Some(issue))
    .then_some(issue)
}

pub(crate) fn is_number(text: &str) -> bool {
    text.starts_with(|c: char| ('1'..='9').contains(&c)) && text.bytes().all(|c| c.is_ascii_digit())
}

/// The issue `text` starts with, `12` or `ENG-12`, ended by the end of `text` or a `-`.
// The shape is fixed so that the slug after it, in `issue-<issue>-<slug>`, is never read as
// part of the issue.
pub(crate) fn leading_issue(text: &str) -> Option<&str> {
    let mut parts = text.split('-');
    let first = parts.next()?;
    if is_number(first) {
        return Some(first);
    }
    let number = parts.next()?;
    let key = first.starts_with(|c: char| c.is_ascii_alphabetic())
        && first
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_');
    (key && is_number(number)).then(|| &text[..first.len() + 1 + number.len()])
}

/// Whether the worker's tickets live outside GitHub: an id pattern or a tracker's write tool is
/// recorded. A pattern that does not compile still counts, so that no GitHub issue passes for
/// the ticket.
fn tracked(config: &Config) -> bool {
    let pattern = config.own("TRACKER_ID_PATTERN").unwrap_or_default();
    !pattern.trim().is_empty() || !config.get("WORKER_TRACKER_TOOL").trim().is_empty()
}

/// The tracker's id of the ticket of worker issue `issue`, `WORKER_TRACKER_ID_PREFIX` glued to
/// it, or None when the ticket is GitHub issue `issue`.
pub(crate) fn ticket_id(config: &Config, issue: &str) -> Option<String> {
    tracked(config).then(|| format!("{}{issue}", config.get("WORKER_TRACKER_ID_PREFIX").trim()))
}

fn pattern(text: &str) -> Regex {
    Regex::new(text).unwrap_or_else(|_| deny("rule: hook pattern. a pattern did not build"))
}

pub(crate) fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// The text with each character outside printable ASCII as a `\uXXXX` escape: a bidi or format
/// character would show the lead one call while another runs, and a control byte could start a
/// line of its own in the lead's inbox. JSON stays the same JSON, since only its strings hold
/// such characters.
pub(crate) fn ascii(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        if (' '..='~').contains(&c) {
            plain.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                plain.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    plain
}

/// Whether the file was written within the window. Its mtime is its age: a retry rewrites a
/// request, and a rename keeps a grant's.
pub(crate) fn fresh(file: &Path) -> bool {
    std::fs::metadata(file)
        .and_then(|meta| meta.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < WINDOW))
}

/// The words of a command the shell runs exactly as written: blank-separated, each made of
/// plain characters and of quoted text that expands nothing. None for anything else, such as a
/// separator, a redirect, a glob, a comment or an expansion.
pub(crate) fn literal_words(command: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => words.extend(word.take()),
            '\'' => {
                let text = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => text.push(c),
                    }
                }
            }
            '"' => {
                let text = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '$' | '`' => return None,
                        '\\' => match chars.next()? {
                            '\n' => {}
                            c @ ('$' | '`' | '"' | '\\') => text.push(c),
                            c => text.extend(['\\', c]),
                        },
                        c => text.push(c),
                    }
                }
            }
            // zsh expands a word that starts with `=` to a command's path.
            '=' if word.is_some() => word.get_or_insert_default().push(c),
            c if c.is_ascii_alphanumeric() || "_./:@%+,-".contains(c) => {
                word.get_or_insert_default().push(c)
            }
            _ => return None,
        }
    }
    words.extend(word);
    Some(words)
}

/// Whether the command is a tracker call a worker makes with no grant: a comment on its own
/// issue of `repo`, a new body for it, or a read of any issue there. Only the listed options
/// pass, so one that deletes a comment, or that posts a file (`--body-file` would publish any
/// file the worker can read), takes the grant route. With `writes` false, the worker's ticket is
/// in another tracker and its number names someone else's issue: only reads pass.
// `gh` reads the repository from the remotes of the directory it runs in, which the worker
// writes (`git remote set-url`, the gh-resolved key), so the call names it with `-R`.
fn tracker_call(command: &str, issue: &str, repo: &str, writes: bool) -> bool {
    let Some(words) = literal_words(command.trim_matches([' ', '\t', '\n'])) else {
        return false;
    };
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let ["gh", "issue", verb, args @ ..] = words.as_slice() else {
        return false;
    };
    let body = ["--body", "-b"];
    let (valued, plain): (&[&str], &[&str]) = match *verb {
        "view" => (
            &["--json", "--jq", "-q", "--template", "-t"],
            &["--comments", "-c"],
        ),
        "comment" => (&body, &["--edit-last", "--create-if-none"]),
        "edit" => (&body, &[]),
        _ => return false,
    };
    let mut numbers = Vec::new();
    let mut aimed = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (option, inline) = arg
            .split_once('=')
            .filter(|(option, _)| option.starts_with("--"))
            .map_or((*arg, None), |(option, value)| (option, Some(value)));
        let names_repo = matches!(option, "-R" | "--repo");
        if names_repo || valued.contains(&option) {
            let Some(value) = inline.or_else(|| args.next().copied()) else {
                return false;
            };
            if names_repo {
                if value != repo {
                    return false;
                }
                aimed = true;
            }
        } else if option.starts_with('-') {
            if inline.is_some() || !plain.contains(&option) {
                return false;
            }
        } else {
            numbers.push(*arg);
        }
    }
    aimed
        && match numbers.as_slice() {
            [number] if *verb == "view" => number.bytes().all(|c| c.is_ascii_digit()),
            [number] => writes && *number == issue,
            _ => false,
        }
}

/// Whether the call is one on the worker's own ticket that needs no grant: an `mcp__*` tool
/// whose ticket key, the first of `WORKER_TRACKER_OWN_KEYS`, names the worker's issue. A `owner`,
/// `repo` or `repository` key must name `repo`, the launcher's repository. An empty key list
/// names no ticket key, so no call passes, an id-only one included.
///
/// The ticket's id is `ticket_id`'s, or the bare issue with no tracker recorded. With
/// `WORKER_TRACKER_TOOL` empty, any tool may write it with listed keys. With it set, only that
/// tool may write, with the listed keys, or a tool of `WORKER_TRACKER_READ_TOOLS` read, with the
/// ticket key and those of `WORKER_TRACKER_READ_KEYS`.
fn own_ticket_call(tool: &str, input: &Value, config: &Config, issue: &str, repo: &str) -> bool {
    let own_keys = config.get("WORKER_TRACKER_OWN_KEYS");
    let own_keys: Vec<&str> = own_keys.split_whitespace().collect();
    let (Some(&ticket_key), Some(args)) = (
        own_keys.first(),
        input.as_object().filter(|_| tool.starts_with("mcp__")),
    ) else {
        return false;
    };
    // A key that names the repository must name the launcher's own, as `tracker_call`'s `-R`
    // must: issue 12 of another repository is not the worker's ticket.
    let (owner, name) = repo.split_once('/').unwrap_or_default();
    let pinned = args.iter().all(|(key, value)| {
        let want = match key.as_str() {
            "owner" => owner,
            "repo" => name,
            "repository" => repo,
            _ => return true,
        };
        !want.is_empty() && value.as_str() == Some(want)
    });
    let write_tool = config.get("WORKER_TRACKER_TOOL");
    let write_tool = write_tool.trim();
    let id = ticket_id(config, issue).unwrap_or_else(|| issue.to_owned());
    let names_own = match args.get(ticket_key) {
        Some(Value::String(text)) => *text == id,
        Some(Value::Number(number)) => id == issue && number.to_string() == issue,
        _ => false,
    };
    let only = |listed: &[&str]| args.keys().all(|key| listed.contains(&key.as_str()));
    let reads = || {
        let tools = config.get("WORKER_TRACKER_READ_TOOLS");
        let keys = config.get("WORKER_TRACKER_READ_KEYS");
        let mut keys: Vec<&str> = keys.split_whitespace().collect();
        keys.push(ticket_key);
        tools.split_whitespace().any(|read| read == tool) && only(&keys)
    };
    pinned
        && names_own
        && match write_tool {
            "" => only(&own_keys),
            _ => tool == write_tool && only(&own_keys) || reads(),
        }
}

/// The words of a command as Python's shlex splits them in POSIX mode: quotes and escapes
/// read, and each run of `();<>|&` a word of its own, with a backslash-newline dropped as the
/// shell drops it. None for an open quote or a trailing backslash.
pub(crate) fn shell_words(command: &str) -> Option<Vec<String>> {
    Some(shell_tokens(command)?.into_iter().map(|t| t.0).collect())
}

/// As `shell_words`, each word with whether it is an operator: an unquoted run of punctuation,
/// which a quoted word of the same characters is not.
pub(crate) fn shell_tokens(command: &str) -> Option<Vec<(String, bool)>> {
    const PUNCTUATION: &str = "();<>|&";
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => words.extend(word.take().map(|w| (w, false))),
            '\\' => match chars.next()? {
                '\n' => {}
                c => word.get_or_insert_default().push(c),
            },
            '\'' => {
                let text = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => text.push(c),
                    }
                }
            }
            '"' => {
                let text = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            '\n' => {}
                            c @ ('"' | '\\') => text.push(c),
                            c => text.extend(['\\', c]),
                        },
                        c => text.push(c),
                    }
                }
            }
            c if PUNCTUATION.contains(c) => {
                words.extend(word.take().map(|w| (w, false)));
                let mut run = String::from(c);
                while let Some(next) = chars.next_if(|next| PUNCTUATION.contains(*next)) {
                    run.push(next);
                }
                words.push((run, true));
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word.map(|w| (w, false)));
    Some(words)
}

/// The commands of a call, split at its separators, with each redirect of stdout or stderr to
/// /dev/null or to another descriptor dropped. None for a call that cannot be read as plain
/// commands: any other redirect, a subshell, a quoted operator.
pub(crate) fn split_commands(words: Vec<String>) -> Option<Vec<Vec<String>>> {
    let mut commands = vec![Vec::new()];
    let mut words = words.into_iter().peekable();
    while let Some(word) = words.next() {
        let current = commands.last_mut()?;
        let from_fd = matches!(current.last().map(String::as_str), Some("1" | "2"));
        if matches!(word.as_str(), "|" | "||" | "&&" | ";" | "&") {
            commands.push(Vec::new());
        } else if from_fd
            && words
                .next_if(|target| match word.as_str() {
                    ">" => target == "/dev/null",
                    ">&" => {
                        target == "-"
                            || !target.is_empty() && target.bytes().all(|c| c.is_ascii_digit())
                    }
                    _ => false,
                })
                .is_some()
        {
            current.pop();
        } else if !word.is_empty() && word.chars().all(|c| "();<>|&".contains(c)) {
            return None;
        } else {
            current.push(word);
        }
    }
    commands.retain(|command| !command.is_empty());
    Some(commands)
}

/// git's subcommand, past its global options, or `alias` when one of them can define one.
fn git_subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut at = 0;
    while let Some(&arg) = args.get(at) {
        if arg.starts_with("--config-env") {
            return Some("alias");
        }
        if [
            "-c",
            "-C",
            "--git-dir",
            "--work-tree",
            "--namespace",
            "--super-prefix",
        ]
        .contains(&arg)
        {
            let value = args.get(at + 1).copied().unwrap_or_default();
            if arg == "-c" && value.to_ascii_lowercase().starts_with("alias.") {
                return Some("alias");
            }
            at += 2;
        } else if arg.starts_with('-') {
            at += 1;
        } else {
            return Some(arg);
        }
    }
    None
}

/// Whether the command's words show git running a push: through a path, an env prefix, an
/// alias or a global option, an expansion where the command word or the subcommand stands, or
/// a git command that runs another (`rebase -x`, `submodule foreach`, `subtree`).
fn runs_push(command: &[&str]) -> bool {
    command.iter().enumerate().any(|(at, word)| {
        let later = &command[at + 1..];
        let alias_key = word
            .to_ascii_lowercase()
            .strip_prefix("git_config_key")
            .and_then(|rest| rest.split_once('='))
            .is_some_and(|(key, value)| key.bytes().all(is_word) && value.starts_with("alias."));
        if alias_key {
            return true;
        }
        at == 0 && word.starts_with('$') && later.iter().any(|w| matches!(*w, "push" | "send-pack"))
            || basename(word) == "git"
                && git_subcommand(later).is_some_and(|sub| {
                    sub.starts_with('$')
                        || matches!(sub, "push" | "send-pack" | "alias")
                        || matches!(
                            sub,
                            "rebase" | "submodule" | "subtree" | "filter-branch" | "bisect"
                        ) && later.iter().any(|w| grep(w, r"\bpush\b"))
                })
    })
}

// Words that run the word after them, each with its options that take a value, and the shell's
// reserved words, which the split keeps as words.
const RUN_NEXT: &[(&str, &[&str])] = &[
    (
        "sudo",
        &[
            "-u", "-g", "-C", "-h", "-p", "-D", "-r", "-t", "-U", "--user", "--group", "--chdir",
        ],
    ),
    ("env", &["-u", "-C", "--unset", "--chdir"]),
    ("nice", &["-n", "--adjustment"]),
    ("timeout", &["-s", "-k", "--signal", "--kill-after"]),
    (
        "xargs",
        &["-I", "-n", "-P", "-d", "-L", "-E", "-s", "-a", "--arg-file"],
    ),
    (
        "stdbuf",
        &["-i", "-o", "-e", "--input", "--output", "--error"],
    ),
    ("exec", &["-a"]),
    ("nohup", &[]),
    ("time", &[]),
    ("command", &[]),
    ("setsid", &[]),
    ("coproc", &[]),
    ("{", &[]),
    ("!", &[]),
    ("if", &[]),
    ("then", &[]),
    ("elif", &[]),
    ("else", &[]),
    ("do", &[]),
    ("while", &[]),
    ("until", &[]),
];

fn secret_file(word: &str) -> bool {
    let name = basename(word).to_ascii_lowercase();
    name.contains("secret") && !name.contains(".test.")
}

/// Whether the argument hands this interpreter its code inline, in a cluster too (`bash -lc`,
/// `python3 -Ic`, `node -pe`); a shell's `-e` is errexit.
fn inline_code(interpreter: &str, arg: &str) -> bool {
    let Some(flags) = arg.strip_prefix('-') else {
        return false;
    };
    let cluster = flags.bytes().all(|c| c.is_ascii_alphabetic());
    match interpreter {
        "bash" | "sh" | "zsh" => cluster && flags.contains('c'),
        "source" | "." => false,
        "node" | "tsx" | "ts-node" | "bun" | "deno" => {
            cluster && flags.contains(['e', 'p'])
                || ["-eval", "-print"].iter().any(|long| {
                    flags
                        .strip_prefix(long)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
                })
        }
        _ => cluster && flags.ends_with('c'),
    }
}

/// Whether the first argument that is no option runs a secrets tool as a command of its own.
fn runs_operand(args: &[&str], value_options: &[&str]) -> bool {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if value_options.contains(arg) {
            at += 2;
        } else if arg.starts_with('-') {
            at += 1;
        } else {
            return runs_secret(&args[at..]);
        }
    }
    false
}

/// The secrets tools: a program, and the words of which one must follow it for the call to be a
/// secrets call (none: any call). The hook refuses these, and `deny_rules` turns the same table
/// into the Bash deny rules of a worker's launch settings, which stop a sandboxed call that
/// Claude Code runs without asking this hook.
const SECRET_TOOLS: &[(&str, &[&str])] = &[
    ("op", &[]),
    ("vault", &[]),
    ("security", &[]),
    ("aws", &["ssm", "secretsmanager"]),
    ("gcloud", &["secrets"]),
];

/// The package managers, which run a script and so a secrets script.
const SCRIPT_RUNNERS: [&str; 3] = ["pnpm", "npm", "yarn"];

/// The Bash deny rules for the secrets tools, in the forms Claude Code matches: the bare name
/// and the system and Homebrew paths (a rule does not match the same program by another path),
/// each with the words before the tool's own, and a secrets script of a package manager. A
/// script rule ends in `secrets*`, never in `secrets:*`, which Claude Code reads as the
/// wildcard suffix `secrets *`.
pub(crate) fn deny_rules() -> Vec<String> {
    let mut rules = Vec::new();
    for (tool, words) in SECRET_TOOLS {
        for dir in ["", "/usr/bin/", "/usr/local/bin/", "/opt/homebrew/bin/"] {
            let program = format!("{dir}{tool}");
            if words.is_empty() {
                rules.push(format!("Bash({program} *)"));
            }
            for word in *words {
                rules.extend([
                    format!("Bash({program} {word} *)"),
                    format!("Bash({program} * {word} *)"),
                    format!("Bash({program} * {word})"),
                ]);
            }
        }
    }
    for runner in SCRIPT_RUNNERS {
        for verb in ["", "run ", "run-script ", "rum ", "urn "] {
            rules.push(format!("Bash({runner} {verb}secrets*)"));
        }
    }
    rules
}

// A miss costs the user one grant and a false refusal one command. The options a runner or an
// interpreter takes a value for are too many to list, so any runner argument before `exec` and
// any interpreter argument before its inline code count.
fn invokes_secret(program: &str, args: &[&str]) -> bool {
    if let Some((_, words)) = SECRET_TOOLS.iter().find(|(tool, _)| *tool == program) {
        return words.is_empty() || args.iter().any(|arg| words.contains(arg));
    }
    let interpreter = matches!(
        program,
        "node" | "tsx" | "ts-node" | "bun" | "deno" | "bash" | "sh" | "zsh" | "source" | "."
    ) || program
        .strip_prefix("python")
        .is_some_and(|version| version.bytes().all(|c| c.is_ascii_digit() || c == b'.'));
    match program {
        "npx" | "bunx" => runs_operand(args, &["-p", "--package"]),
        "pnpm" | "npm" | "yarn" => {
            let exec = args
                .iter()
                .position(|arg| matches!(*arg, "exec" | "dlx"))
                .unwrap_or(args.len());
            let script = |arg: &&str| {
                arg.strip_prefix("secrets")
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '.', '_', '-']))
            };
            args[..exec].iter().any(script)
                || match args.get(exec + 1..) {
                    Some(executed) => runs_operand(executed, &["-p", "--package"]),
                    // A bin run by name (`pnpm tsx x.mjs`).
                    None => runs_operand(
                        args,
                        &["--filter", "-F", "-C", "--dir", "--prefix", "--workspace"],
                    ),
                }
        }
        _ if secret_file(program) => true,
        _ if interpreter => args
            .iter()
            .take_while(|arg| !inline_code(program, arg))
            .any(|arg| !arg.starts_with('-') && secret_file(arg)),
        _ => false,
    }
}

/// Whether the command's own word runs a secrets tool, past the words that only run the next
/// one. A secret named in an argument, a heredoc or a string a shell runs is no match: file
/// names and commit subjects name the word all the time.
fn runs_secret(command: &[&str]) -> bool {
    let mut value_options: &[&str] = &[];
    let mut wrapped = false;
    let mut at = 0;
    while let Some(word) = command.get(at) {
        // macOS finds `SECURITY` as `security`.
        let name = &basename(word).to_ascii_lowercase();
        let assignment = word
            .split_once('=')
            .is_some_and(|(name, _)| !name.is_empty() && name.bytes().all(is_word));
        // A number is timeout's duration.
        let number = word.strip_suffix(['s', 'm', 'h', 'd']).unwrap_or(word);
        let duration = number.starts_with(|c: char| c.is_ascii_digit())
            && number.bytes().all(|c| c.is_ascii_digit() || c == b'.');
        if let Some((_, options)) = RUN_NEXT.iter().find(|(prefix, _)| *prefix == name) {
            wrapped |= !options.is_empty();
            value_options = options;
            at += 1;
        } else if value_options.contains(word) {
            at += 2;
        } else if word.starts_with('-') || assignment || duration {
            at += 1;
        } else {
            let rest = &command[at + 1..];
            // The options a wrapper takes a value for are too many to list: a secrets tool
            // named anywhere after a wrapper or a package runner counts.
            let runner = wrapped
                || matches!(name.as_str(), "npx" | "bunx")
                || SCRIPT_RUNNERS.contains(&name.as_str());
            return invokes_secret(name, rest)
                || runner
                    && rest.iter().enumerate().any(|(i, later)| {
                        let tool = basename(later).to_ascii_lowercase();
                        SECRET_TOOLS.iter().any(|(t, _)| *t == tool)
                            && invokes_secret(&tool, &rest[i + 1..])
                    });
        }
    }
    false
}

/// Whether `command` is, byte for byte, the command `worker-merge` printed for `worker`, which
/// the state directory holds and the worker's sandbox cannot write.
fn is_stored_merge_command(worker: &str, command: &str) -> bool {
    agent_work(project_dir())
        .map(|dir| dir.join(format!("merge-command.{worker}")))
        .and_then(|file| std::fs::read_to_string(file).ok())
        .as_deref()
        == Some(command)
}

/// The worker the launcher named in the session's environment, if there is one.
fn worker_from_env() -> Option<String> {
    std::env::var("AGENT_WORKER")
        .ok()
        .filter(|name| !name.is_empty())
}

/// Whether a call stays in the sandbox: one that asks to leave it takes the grant route.
fn is_sandboxed(input: &Value) -> bool {
    matches!(
        input["dangerouslyDisableSandbox"],
        Value::Null | Value::Bool(false)
    )
}

/// The `PreToolUse` hook of a worker's launch settings: deny a Bash call that runs a secrets
/// tool, and ask on one that runs a script no reviewer saw. A sandboxed call that auto-allow runs
/// never reaches `run`, and a deny rule matches the call's raw text, which misses another letter
/// case and a package runner.
pub fn run_secrets() {
    let Some(payload) = payload() else { return };
    SUBAGENT.store(!payload["agent_id"].is_null(), Ordering::Relaxed);
    if let Some(reason) = crate::comment_leak::refusal(&payload) {
        secrets_deny(&reason, false);
        return;
    }
    // An MCP call has no shell, so only the user's own words and merges are looked for.
    if let Some(segment) = mcp_users_own(
        payload["tool_name"].as_str().unwrap_or_default(),
        &payload["tool_input"],
    ) {
        secrets_deny(
            &named(
                "an MCP call that merges or carries the user's own words",
                &segment,
            ),
            false,
        );
        return;
    }
    if payload["tool_name"] != "Bash" {
        return;
    }
    let command = payload["tool_input"]["command"]
        .as_str()
        .unwrap_or_default();
    // The stored merge command names hidden files, which the word scan reads as a secrets tool.
    // `run` allows it, so no deny may come first; one byte off meets the scan below.
    if is_sandboxed(&payload["tool_input"])
        && worker_from_env().is_some_and(|worker| is_stored_merge_command(&worker, command))
    {
        return;
    }
    if names_review_marker(command) {
        secrets_deny(
            "a review marker, which only the repository owner's own PR comment may carry",
            false,
        );
        return;
    }
    // A newline ends a command, but a backslash-newline is a continuation, which `shell_words`
    // drops only if it still sees it: a backslash that an earlier backslash escapes is none.
    let mut flat = String::new();
    let mut escaped = false;
    for c in command.chars() {
        match c {
            '\n' if !escaped => flat.push(';'),
            _ => flat.push(c),
        }
        escaped = c == '\\' && !escaped;
    }
    // `shell_words` knows no comment and no `$(` inside double quotes, so a call with either
    // also goes to the word scan: the denies of both checks count. So does a call with a
    // construct the split cannot read (an expansion, a backtick, a function body, `-exec`,
    // `eval`, a shell's `-c`): a tool named anywhere in it is refused.
    let words = shell_words(&flat);
    // The words are read as the shell reads them, quotes and backslashes gone (`ev''al`).
    let decoded = words
        .as_ref()
        .map(|words| words.join(" "))
        .unwrap_or_default();
    // fish takes its code in any option cluster (`-ic'code'`, `-iC`) and any prefix of
    // `--command`, so a fish call with an option that may carry code is refused outright.
    // A call the split cannot read is refused whatever it holds: bash joins `fi''sh` and
    // `f\ish`, so no text match of the raw call can be trusted.
    let Some(split) = words.as_ref() else {
        secrets_deny(
            "a call the splitter cannot read (an unbalanced quote or a trailing backslash): rewrite it without them",
            false,
        );
        return;
    };
    // In one literal `gh issue` or `gh pr` command, `fish` (a repository's name) is no shell.
    // An alias nested under either that runs one is not seen.
    let gh_ticket = literal_words(command.trim_matches([' ', '\t', '\n'])).is_some_and(|words| {
        matches!(words.as_slice(), [gh, noun, ..] if gh == "gh" && (noun == "issue" || noun == "pr"))
    });
    let fish_inline = !gh_ticket
        && split.iter().enumerate().any(|(at, word)| {
            basename(word).eq_ignore_ascii_case("fish")
                && split[at + 1..].iter().any(|arg| {
                    arg.starts_with("--")
                        || arg.strip_prefix('-').is_some_and(|flags| {
                            flags
                                .chars()
                                .take_while(char::is_ascii_alphabetic)
                                .any(|c| matches!(c, 'c' | 'C'))
                        })
                })
        });
    if fish_inline {
        secrets_deny("fish with inline code, which no text match reads", true);
        return;
    }
    let worker = worker_from_env();
    let issue_write = issue_write(split, worker.as_deref().and_then(issue_of));
    let unreadable = ["`", "$", "-exec", "\r"]
        .iter()
        .any(|text| command.contains(text) || decoded.contains(text))
        || [command, decoded.as_str()].iter().any(|text| {
            text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|word| matches!(word, "function" | "eval"))
        })
        || words.as_ref().is_some_and(|words| {
            // Any option may stand before the `-c`, and macOS finds `BASH` as `bash`.
            words.iter().enumerate().any(|(at, word)| {
                let shell = basename(word).to_ascii_lowercase();
                matches!(
                    shell.as_str(),
                    "bash"
                        | "sh"
                        | "zsh"
                        | "dash"
                        | "ksh"
                        | "fish"
                        | "csh"
                        | "tcsh"
                        | "rbash"
                        | "ash"
                        | "mksh"
                ) && !(gh_ticket && shell == "fish")
                    && words[at + 1..].iter().any(|arg| {
                        // fish takes any prefix of `--command` and `-c'code'` or `-C`.
                        inline_code("sh", arg)
                            || arg.starts_with("--")
                            || arg.starts_with("-c")
                            || arg.strip_prefix('-').is_some_and(|f| f.contains('C'))
                    })
            })
        });
    let plain = !command.contains('#') && !unreadable && words.is_some();
    let parsed = words.and_then(split_commands);
    let found = parsed.as_ref().and_then(|commands| {
        commands
            .iter()
            .map(|words| words.iter().map(String::as_str).collect::<Vec<_>>())
            // A command named by an expansion is unreadable.
            .find(|words| runs_secret(words) || words.first().is_some_and(|w| w.starts_with('$')))
            .map(|words| words.join(" "))
    });
    let shown = match found {
        Some(found) => Some(found),
        None if parsed.is_some() && plain => None,
        // A call that no plain split reads (a redirect, subshell, heredoc or open quote) is
        // judged by its words alone, so it fails closed: a false refusal costs one command.
        None => {
            // The shell drops quotes and backslashes and joins the pieces (`sec''urity`).
            // A backslash-newline goes whole, as in `flat`.
            // The state directory and the project root are the launcher's paths, not the
            // call's words: a component named `vault` or `op` in one would refuse every
            // status append and recorded merge command.
            // A `$` that opens a quote is dropped with it (`o$'p'` is `op`).
            let mut bare = command.replace("$'", "'").replace("$\"", "\"");
            let cwd = payload["cwd"].as_str().unwrap_or(".");
            let root = git(
                cwd,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .and_then(|common| Path::new(&common).parent().map(|p| p.display().to_string()));
            let work = agent_work(cwd).map(|work| work.display().to_string());
            for path in [work, root].into_iter().flatten() {
                if path.len() > 1 {
                    bare = bare.replace(&path, " ");
                }
            }
            // A comment ends at a backslash-newline, so the lines also count apart.
            let fish_hit = std::cell::Cell::new(false);
            let seen = [true, false].into_iter().any(|join| {
                let mut lower = String::new();
                let mut escaped = false;
                for c in bare.to_ascii_lowercase().chars() {
                    if escaped && c == '\n' {
                        escaped = false;
                        if !join {
                            lower.push(' ');
                        }
                        continue;
                    }
                    escaped = c == '\\' && !escaped;
                    if !matches!(c, '\'' | '"' | '\\') {
                        lower.push(c);
                    }
                }
                // Code attached to `-c` (`fish -c'op x'`) is a word of its own.
                let lower = lower.replace(" -c", " -c ");
                let words: Vec<&str> = lower
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                    .collect();
                // The scan decodes `fi$'s'h` to `fish`: a later `--` word or a short cluster
                // holding `c` (`C` is lowered) may carry its code.
                let fish = !gh_ticket
                    && words.iter().enumerate().any(|(at, word)| {
                        *word == "fish"
                            && words[at + 1..].iter().any(|arg| {
                                arg.starts_with("--")
                                    || arg.strip_prefix('-').is_some_and(|flags| {
                                        flags
                                            .chars()
                                            .take_while(char::is_ascii_alphabetic)
                                            .any(|c| c == 'c')
                                    })
                            })
                    });
                fish_hit.set(fish_hit.get() || fish);
                let tool = SECRET_TOOLS.iter().any(|(tool, needs)| {
                    words.contains(tool)
                        && (needs.is_empty() || needs.iter().any(|word| words.contains(word)))
                });
                // A script named for secrets, run by any word the call hides it behind.
                let script = SCRIPT_RUNNERS.iter().any(|runner| words.contains(runner))
                    && words.iter().any(|word| {
                        word.strip_prefix("secrets")
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['_', '-']))
                    });
                // A script file named for secrets (`secrets.sh`, `load_secrets.py`) behind a
                // call the split cannot read; a status line that says `secrets` is no file.
                let file = lower
                    .split(|c: char| !(c.is_ascii_alphanumeric() || "_-./".contains(c)))
                    .any(|token| {
                        let name = basename(token);
                        let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
                        name.starts_with("secrets") && !ext.is_empty()
                            || name.contains("secret")
                                && matches!(
                                    ext,
                                    "sh" | "bash"
                                        | "zsh"
                                        | "py"
                                        | "pl"
                                        | "rb"
                                        | "js"
                                        | "mjs"
                                        | "cjs"
                                        | "ts"
                                        | "mts"
                                )
                    });
                tool || script || file || fish
            });
            if fish_hit.get() {
                secrets_deny("fish with inline code, which no text match reads", true);
                return;
            }
            seen.then(|| command.to_owned())
        }
    };
    if let Some(shown) = shown {
        secrets_deny(&named("a secrets tool", &shown), true);
        return;
    }
    // After every deny, which wins. The ask reaches `run`, which records it for the lead's grant,
    // or denies it with no request in a subagent.
    let cwd = payload["cwd"].as_str().unwrap_or(".");
    if let Some(segment) = unreviewed_script(command, cwd) {
        pre_tool_use("ask", &named("a script no reviewer saw", &segment));
    } else if let Some(segment) = issue_write {
        // Auto-allow runs a sandboxed `gh` with no dialog, so `run` alone would never see it.
        if tracked(&Config::load_main(project_dir())) {
            let head = "a call that can write a GitHub issue, while the worker's ticket is in another tracker";
            pre_tool_use("ask", &named(head, &segment));
        }
    }
}

/// The `gh` call the words hold that can write a GitHub issue: a writing `gh issue` verb, or a
/// `gh api` call of any method on `issues/<N>`, `<N>` the issue's number (a tracker id's digits,
/// which a worker may take for a GitHub number), with options anywhere before either. It
/// catches accidents: a GraphQL or comment id names no issue number, and code a wrapper is handed
/// in quotes is one word, which `push-gate` asks on.
fn issue_write(words: &[String], issue: Option<&str>) -> Option<String> {
    const VERBS: [&str; 11] = [
        "close", "comment", "delete", "develop", "edit", "lock", "pin", "reopen", "transfer",
        "unlock", "unpin",
    ];
    let own = issue
        .and_then(|issue| issue.rsplit('-').next())
        .map(|number| pattern(&format!(r"issues/{number}\b")));
    let separator = |word: &String| matches!(word.as_str(), "|" | "||" | "&&" | ";" | "&");
    words.split(separator).find_map(|command| {
        let at = command
            .iter()
            .position(|word| basename(word).eq_ignore_ascii_case("gh"))?;
        let rest = &command[at + 1..];
        let after = |group: &str| {
            let at = rest.iter().position(|word| word == group);
            at.map_or(&[][..], |at| &rest[at + 1..]).iter()
        };
        let verb = after("issue").any(|word| VERBS.contains(&word.as_str()));
        let path = own
            .as_ref()
            .is_some_and(|own| after("api").any(|word| own.is_match(word)));
        (verb || path).then(|| command.join(" "))
    })
}

/// Whether `text` carries a review marker (`review-cut:` or `review-overrule:`), in any letter
/// case. Only the repository owner's own PR comment may carry one, so `worker-secrets` and
/// `worker-fence` refuse it in any worker call or file write: `names_merge` runs only for a
/// call that asks permission, and a plain `gh pr comment` never does.
pub fn names_review_marker(text: &str) -> bool {
    pattern(r"(?i)review-(cut|overrule):")
        .is_match(&join_continuations(text).replace(['\\', '"', '\''], ""))
}

/// A backslash-newline is nothing in the shell: raw in a command, spelt `\\\n` in JSON text.
fn join_continuations(text: &str) -> String {
    text.replace("\\\n", "").replace(r"\\\n", "")
}

fn secrets_deny(shown: &str, own: bool) {
    let advice = match (own, SUBAGENT.load(Ordering::Relaxed)) {
        (false, _) => "",
        (true, false) => {
            " A secrets tool is the user's own to run: give the lead the exact command for the user."
        }
        (true, true) => " A secrets tool is the user's own to run.",
    };
    let report = report_back();
    pre_tool_use("deny", &format!("{shown}.{advice}{report}"));
}

fn pre_tool_use(decision: &str, reason: &str) {
    println!(
        "{}",
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
            "permissionDecisionReason": format!("worker-secrets: {reason}"),
        }})
    );
}

/// The text by which a shell or file tool's input names a merge, the frozen-path allow list,
/// the size waiver or a review marker (`review-cut:`, `review-overrule:`, which only the
/// owner's PR comment may carry), if it does. It reads the input's JSON, so a mention in any field counts: a false refusal costs
/// the user one command, and a miss would make a merge grantable. Quotes and backslashes go
/// first (`mer\ge`, `"me"rge`). A merge can hide from the words, so these count as one too:
/// `gh auth token` (the token merges through any client), a `gh api` body read from a file, and
/// a `$`, backtick or brace where gh's command, a pr verb, the segment after `pulls/<n>/` or the
/// start of a query stands. A read naming mergeStateStatus or mergeable passes.
fn names_merge(input: &str) -> Option<String> {
    // An escaped backslash goes before the escapes it could pass for, so `me\rge` is not read
    // as a carriage return, and a backslash-newline is nothing, as in the shell. A real
    // newline, tab or carriage return is a blank, so a `merge` that ends a line keeps its
    // word boundary.
    let mut joined = join_continuations(input).replace(r"\\", "");
    // The patterns anchored before `gh` also run on a copy where a backslash-newline and a
    // spelt-out `\n` leave a blank, since joining can put a letter before `gh`.
    let mut spaced = input.to_owned();
    for escape in ["n", "t", "r"] {
        joined = joined.replace(&format!(r"\{escape}"), " ");
        spaced = spaced.replace(&format!(r"\\{escape}"), " ");
    }
    let before = r"(^|[^\w.-]|\$\w*)g\$?h\s";
    let merges = pattern(&format!(
        "{}{}{}{}{}{}",
        r"(?i)frozen-allow|size-waiver|review-cut:|review-overrule:",
        r"|g\$?h\s.*pr\s(.*\W)?merge(\W|$)",
        r"|g\$?h\s.*api\s.*(/merge|mergePullRequest|mergeBranch|AutoMerge|enqueuePullRequest)",
        format_args!(r"|{before}.*api\s.*(--input|=@|pulls/[^/\s]+/[^/\s,]*[$`{{]|query=[$`])"),
        format_args!(r"|{before}+auth\s+([^;&|]*\s)?token([^\w-]|$)"),
        format_args!(r"|{before}+(pr\s+)?([^-\s]\S*)?[$`{{]"),
    ));
    [joined, spaced].iter().find_map(|text| {
        let text = text.replace(['\\', '"', '\''], "");
        merges
            .find(&text)
            .map(|found| found.as_str().trim().to_owned())
    })
}

/// What in an MCP tool call keeps it the user's own, if anything: a review marker, `frozen-allow`
/// or `size-waiver` in the tool name or in a key or string of the input, `merge` or `enqueue` in
/// the tool name, or in the input a merge mutation name (`mergePullRequest`,
/// `enablePullRequestAutoMerge`, `enqueuePullRequest`, `mergeBranch`, in any letter case). The
/// input's strings are read decoded (a four-digit `\u` escape, also one a string itself holds,
/// is its character) with a newline, tab or carriage
/// return as a blank. Reads of `mergeable` or `mergeStateStatus` and prose such as "ready to
/// merge" or `src/merge.rs` pass; a REST merge by path takes the grant route, which every MCP
/// call but the own ticket's does. There is no shell in the call, so no token read to look for.
pub fn mcp_users_own(tool: &str, input: &Value) -> Option<String> {
    fn strings(value: &Value, out: &mut String) {
        match value {
            Value::String(text) => {
                out.push_str(text);
                out.push(' ');
            }
            Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
            Value::Object(map) => map.iter().for_each(|(key, item)| {
                out.push_str(key);
                out.push(' ');
                strings(item, out);
            }),
            other => {
                out.push_str(&other.to_string());
                out.push(' ');
            }
        }
    }
    let mut shown = String::new();
    strings(input, &mut shown);
    // A string can hold the six characters of an escape, which a server or forge decodes again.
    let shown = pattern(r"\\u([0-9a-fA-F]{4})")
        .replace_all(&shown, |found: &regex_lite::Captures| {
            u32::from_str_radix(&found[1], 16)
                .ok()
                .and_then(char::from_u32)
                .map_or_else(|| found[0].to_owned(), String::from)
        })
        // A backslash-newline is a continuation, as in a shell: it joins before a newline blanks.
        .replace("\\\r\n", "")
        .replace("\\\n", "")
        .replace(['\n', '\t', '\r'], " ");
    if !tool.starts_with("mcp__") {
        return None;
    }
    let lowered = tool.to_ascii_lowercase();
    if lowered.contains("merge") || lowered.contains("enqueue") {
        return Some(tool.to_owned());
    }
    let text = format!("{tool} {shown}");
    if names_review_marker(&text) {
        return Some("a review marker".to_owned());
    }
    pattern(
        r"(?i)frozen-allow|size-waiver|mergePullRequest|enablePullRequestAutoMerge|enableAutoMerge|enqueuePullRequest|mergeBranch",
    )
    .find(&text.replace(['\\', '"', '\''], ""))
    .map(|found| found.as_str().to_owned())
}

/// The remote and branch of a push in the one shape that ties it to HEAD (see `PUSH_SHAPE`).
pub(crate) fn lone_push(command: &str) -> Option<(&str, &str)> {
    let ref_name = "([A-Za-z0-9._/@][A-Za-z0-9._/@-]*)";
    let shape = pattern(&format!(
        "^git push(?: -u| --set-upstream)? {ref_name} {ref_name}(?: 2>&1| 2>/dev/null)?$"
    ));
    // Only the blanks the shell drops: a trailing no-break space belongs to the last word.
    let words = shape.captures(command.trim_matches([' ', '\t', '\n']))?;
    Some((words.get(1)?.as_str(), words.get(2)?.as_str()))
}

pub fn run() {
    // The hook can sit in settings every session reads. A session that is no worker gets no
    // decision from it, so its dialog opens as usual.
    let Some(worker) = worker_from_env() else {
        return;
    };
    let Some(issue) = issue_of(&worker) else {
        deny("rule: worker name. AGENT_WORKER is not a worker name (<handle>-<issue number>), so the launcher did not start this session");
    };
    let payload = payload().unwrap_or_else(|| deny("rule: request payload. unreadable request"));
    // The harness sets `agent_id` for a subagent's call only; no word of the call can.
    SUBAGENT.store(!payload["agent_id"].is_null(), Ordering::Relaxed);
    let tool = payload["tool_name"].as_str().unwrap_or_default();
    let input = &payload["tool_input"];
    let cwd = payload["cwd"].as_str().unwrap_or(".");
    let command = match tool {
        "Bash" => input["command"].as_str().unwrap_or_default(),
        _ => "",
    };
    // serde_json keeps an object's keys sorted, so a call has one text whatever order its keys
    // came in.
    let shown = ascii(&input.to_string());

    // A standing yes is for a call the sandbox holds. One that asks to leave it takes the grant
    // route, where the lead sees the flag in the input.
    let sandboxed = is_sandboxed(input);
    // The launcher names the repository in the session's environment, which no call of the
    // worker's can change.
    let repo = std::env::var("AGENT_GH_REPO").unwrap_or_default();
    let flat = command.replace('\n', ";");
    // The settings by any path that can reach them: the directory itself, a `.` or empty segment
    // on the way, a glob in the file's name, an expansion that can spell `..` (in a path under
    // the directory, or at the head of any later segment), or a `..` segment anywhere after
    // it: in a later word (a `cd` first), or glued to a short option (`cp -t..`).
    let settings = pattern(
        r"(?is)\.claude(/+(\./+)*\.?)?($|[^\w./-]|settings[^/]*\.json|[^/\s]*[*?\[{$])|\.claude/\S*[{$`]|\.claude/.*[^\w.-]\.[^/\s]*[{$`*?\[]|\.claude.*([^\w.-]|\s-\w+)\.\.([^\w.-]|$)",
    );
    let names_settings = |text: &str| settings.is_match(&text.replace(['\\', '"', '\''], ""));
    let work = agent_work(project_dir());
    // Before the words that keep a call the user's own: the line is text, which may well name a
    // merge. One that names the settings gets no standing allow. Before the profile too, so
    // that a worker can report one that cannot be read.
    if sandboxed
        && tool == "Bash"
        && !names_settings(&format!("{cwd} {flat}"))
        && work
            .as_deref()
            .is_some_and(|work| status_append(command, work, &worker))
    {
        allow();
    }
    // The keys are read from the main checkout: a worktree's project.env is its branch's copy.
    let config = Config::read_main(project_dir()).unwrap_or_else(|reason| {
        deny(&format!(
            "rule: project.env. {reason} Only the lead or the user can repair it."
        ))
    });
    let github = !tracked(&config);
    if sandboxed && !repo.is_empty() && tracker_call(command, issue, &repo, github) {
        allow();
    }
    // A tool of an MCP server is no shell or file tool, so `users_own` below skips it, and the
    // own-ticket allow comes before the grant route: the user's own words are refused first.
    if let Some(segment) = mcp_users_own(tool, input) {
        let head = named(
            "an MCP call that merges or carries the user's own words",
            &segment,
        );
        deny(&format!("{head}. Refused with no grant route: a merge, frozen-allow, size-waiver and a review marker are the user's own, in an MCP call as in a shell one.{}", hand_over("request")));
    }
    if sandboxed && tool.starts_with("mcp__") && own_ticket_call(tool, input, &config, issue, &repo)
    {
        allow();
    }

    // The one command `worker-merge` printed for this worker, which the state directory holds
    // and the worker's sandbox cannot write. Any other byte goes through the rules below.
    if sandboxed && tool == "Bash" && is_stored_merge_command(&worker, command) {
        allow();
    }

    // A skill is instructions and the `allowed-tools` it declares, both reviewed with its files.
    // Every other skill takes the grant route.
    if sandboxed && tool == "Skill" && input["skill"].as_str().is_some_and(reviewed_skill) {
        allow();
    }

    let parsed = shell_words(&flat).and_then(split_commands);
    let commands: Vec<Vec<&str>> = parsed
        .iter()
        .flatten()
        .map(|command| command.iter().map(String::as_str).collect())
        .collect();
    // A shell call that names the settings passes only when every command in it is a known
    // read, so a write form the list does not know is refused; a file tool aimed at them is
    // refused whatever it does.
    let root = project_dir();
    let roots = Roots::new(&config, work.as_deref());
    let reads = known_reads(command, cwd, &root, &roots, work.as_deref(), &worker);
    // A file tool runs no command, so only its path can aim it at the settings.
    let reads_only = tool != "Bash" || reads.is_some();
    // The first rule that keeps the call the user's own, with the part of the call it matched.
    let users_own = || {
        names_merge(&shown)
            .map(|words| ("merge, token read or waiver words", words))
            // The words alone miss a `gh` the shell rewrites (`$(which gh)`, `gh${IFS}pr`,
            // `xargs gh`), so a shape the push gate does not list never reaches the lead.
            .or_else(|| {
                // A `cd` counts only where `known_reads` saw it land inside the worktree.
                let cd = reads.is_some();
                (!gh_listed(command, cd)).then(|| {
                    let segment = commands
                        .iter()
                        .map(|words| words.join(" "))
                        .find(|segment| !gh_listed(segment, cd))
                        .unwrap_or_else(|| command.to_owned());
                    ("gh in a shape the push gate does not list", segment)
                })
            })
            // A `cd` in an earlier call leaves the session inside the directory, which the
            // call then reaches without naming it.
            .or_else(|| {
                if reads_only || !names_settings(&format!("{cwd} {flat}")) {
                    return None;
                }
                if parsed.is_none() || flat.contains(['$', '`']) {
                    let rule = "a call naming .claude settings or the directory, with a redirect, heredoc, subshell, open quote, $ or backtick";
                    return Some((rule, command.to_owned()));
                }
                let rule = if names_settings(&format!("{cwd} ")) {
                    "a command that is no known read, run from inside the .claude directory"
                } else {
                    "a call naming .claude settings or the directory, with a command that is no known read"
                };
                // A `cd` is judged with the chain it starts, so no `cd` is named as the writer.
                let writer = commands.iter().find(|words| {
                    words.first() != Some(&"cd") && !read_only(words)
                });
                Some(match writer {
                    Some(words) => (rule, words.join(" ")),
                    // Each command is a read, so the strict parser refused how it is written.
                    None => (
                        "a call naming .claude settings or the directory, in a shape no known read takes (a ^, ~, glob, comment, backslash or &, or a cd that does not start with / or ./ or that holds ..)",
                        command.to_owned(),
                    ),
                })
            })
            .or_else(|| {
                let secret = commands.iter().find(|words| runs_secret(words))?;
                Some(("a secrets tool", secret.join(" ")))
            })
            .or_else(|| {
                let path = [&input["file_path"], &input["notebook_path"]]
                    .iter()
                    .filter_map(|path| path.as_str())
                    .find(|path| {
                        // A link, as the file or on the way to it, must not hide the settings.
                        let path = Path::new(cwd).join(path);
                        let linked = path.parent().zip(path.file_name()).and_then(|(dir, name)| {
                            Some(dir.canonicalize().ok()?.join(name))
                        });
                        [path.canonicalize().ok(), linked, Some(path)]
                            .iter()
                            .flatten()
                            .any(|path| settings.is_match(&path.to_string_lossy()))
                    })?;
                Some((
                    "a file tool aimed at .claude settings or the directory",
                    path.to_owned(),
                ))
            })
    };
    let guarded = matches!(tool, "Bash" | "Edit" | "Write" | "NotebookEdit");
    if let Some((rule, segment)) = guarded.then(users_own).flatten() {
        let head = named(rule, &segment);
        deny(&format!("{head}. Refused with no grant route: merges, token reads, secrets tools, a gh call in a shape the push gate does not list, and any change to .claude/settings*.json, frozen-allow or size-waiver are the user's own to run.{} If the call only mentions gh or a merge in its text (a PR body with a Merge danger heading, a commit message), write that text to a file with the Write tool and pass the file (--body-file, -F), never inline. Name a file under .claude by its full literal path, with no expansion in it, and no .. or dot-led expansion after it, never the directory.", hand_over("command")));
    }

    // HEAD names what a push sends only when the push is the whole call, run in the session's
    // directory for the checked-out branch. A push in any other shape is refused with no grant
    // route. A push the words do not show (a string a shell runs, an expansion) takes the grant
    // route like any Bash call, with HEAD hashed in.
    let lone_push = lone_push(command);
    let unbound = commands.iter().find(|command| runs_push(command));
    if let (None, Some(push)) = (lone_push, unbound) {
        let head = named("a push that is not the whole call", &push.join(" "));
        deny(&format!("{head}. {PUSH_SHAPE}. Run the push on its own."));
    }

    // A call of known reads changes no file, so the worker needs no one's go for it. One that
    // names the settings still does, as does one that names a file outside the worktree, the read
    // roots and the worker's handoffs (a key or a token it could then post) or a git read outside the
    // session's own repository.
    // A `for` loop can spell the name from its list and its body, so the text it expands to is
    // checked too.
    let looped = loops(command).unwrap_or_default().replace('\n', ";");
    if sandboxed
        && !names_settings(&format!("{cwd} {flat}"))
        && !names_settings(&format!("{cwd} {looped}"))
        && reads.is_some_and(|reads| {
            reads.contained && reads.git_dirs.iter().all(|dir| own_repository(dir, &root))
        })
    {
        allow();
    }

    // A grant is for the HEAD the lead saw: a retry after a commit is a new request. A
    // directory with no commit fails here and hashes an empty HEAD.
    let rev = (tool == "Bash")
        .then(|| git(cwd, &["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"]))
        .flatten();
    let (head, checked_out) = rev
        .as_deref()
        .and_then(|rev| rev.split_once('\n'))
        .unwrap_or_default();
    let Some(work) = work else {
        deny("rule: state directory. no state directory: AGENT_WORK is unset and the project is no git checkout");
    };

    if let Some((remote, branch)) = lone_push {
        // A detached HEAD reads `HEAD`.
        let Some(current) = checked_out.strip_prefix("refs/heads/") else {
            let head = named("a push with no readable branch at HEAD", command);
            deny(&format!("{head}. could not read HEAD in the session's directory, so the push cannot be tied to a commit"));
        };
        if current != branch {
            let head = named("a push of a branch that is not checked out", command);
            deny(&format!(
                "{head}. {PUSH_SHAPE}: {branch} is not the checked-out branch."
            ));
        }
        // The approved plan is the go for every push of the worker's own branch, to the one URL
        // the lead listed and under no setting that sends it to another ref or sends more.
        let prefix = Some(config.get("WORKTREE_BRANCH_PREFIX"))
            .filter(|prefix| !prefix.is_empty())
            .unwrap_or_else(|| "feature".into());
        if sandboxed
            && !repo.is_empty()
            && remote == "origin"
            && *branch == format!("{prefix}/issue-{issue}")
            && !remapped(cwd)
            && push_url(cwd).is_some_and(|url| planned(branch, &url))
        {
            allow();
        }
    }

    // A subagent's refusal asks the lead for nothing, and it spends no grant of its worker's.
    if SUBAGENT.load(Ordering::Relaxed) {
        deny(&format!(
            "rule: no standing allow ({STANDING}), and a subagent's call has no grant route."
        ));
    }

    // A grant is also for the files the call can run: a script edited since the request makes
    // the retry a new request. The files are read by their stat, as git's own index does, since
    // `git status` would run the clean filters the repository's config names, and the worker
    // writes that config while this hook runs outside its sandbox. The worker also writes the
    // ignore rules, so a file the command's text names is bound whatever the listing holds,
    // and a symlink with the file it leads to. The hook's words are not the shell's around a
    // comment, a heredoc or `$'...'`, so the text is also read between its quotes and with
    // its quotes dropped, and each candidate again after an `=`. The match is by text and
    // misses a path the shell would build, so the request records what it found as `watched`:
    // the lead sees there which script the grant does not bind.
    let mut files = Sha256::new();
    let mut watched = Vec::new();
    if tool == "Bash" {
        // With an untracked cache, a listing of untracked files runs the core.fsmonitor command.
        let Some(listed) = git(
            cwd,
            &[
                "-c",
                "core.fsmonitor=",
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                ":/",
            ],
        ) else {
            let head = named("a Bash call from outside a checkout", command);
            deny(&format!("{head}. a Bash call can be granted only from inside a checkout, where the grant is bound to its files. Run it from your worktree."));
        };
        let Some(words) = shell_words(command) else {
            let head = named("a call that cannot be split into words", command);
            deny(&format!("{head}. a Bash call the hook cannot split into words (an open quote or a trailing backslash; a lone apostrophe in a comment or a heredoc counts as one) cannot be bound to the files it names. Rephrase it, or put the text in a file."));
        };
        let joined = command.replace("\\\n", "");
        let bare = joined
            .replace("$'", "")
            .replace("$\"", "")
            .replace(['\'', '"'], "");
        watched = words
            .iter()
            .map(String::as_str)
            .chain(joined.split(['\'', '"']))
            .chain(bare.split(|c: char| c.is_whitespace() || "();<>|&`".contains(c)))
            .flat_map(|word| {
                let values = word.match_indices('=').map(move |(at, _)| &word[at + 1..]);
                std::iter::once(word).chain(values)
            })
            .filter(|word| Path::new(cwd).join(word).is_file())
            .map(str::to_owned)
            .collect();
        watched.sort_unstable();
        watched.dedup();
        for file in listed
            .split('\0')
            .filter(|file| !file.is_empty())
            .chain(watched.iter().map(String::as_str))
        {
            let path = Path::new(cwd).join(file);
            // A directory's stat moves with every entry made in it, so a link is followed only
            // to a file. The inode tells a file from one swapped in with the same size and time.
            let stat = [
                std::fs::symlink_metadata(&path).ok(),
                std::fs::metadata(&path).ok().filter(|meta| meta.is_file()),
            ]
            .map(|meta| {
                meta.map(|meta| (meta.ino(), meta.size(), meta.ctime(), meta.ctime_nsec()))
            });
            files.update(format!("{file}\0{stat:?}\n"));
        }
    }

    // The whole digest: the worker picks every hashed byte, so a short id is one it could
    // collide, reusing a grant for a call the user never saw.
    let id = format!(
        "{:x}",
        Sha256::digest(format!(
            "{worker}\n{tool}\n{shown}\n{}\n{head}\n{:x}",
            ascii(cwd),
            files.finalize()
        ))
    );
    let grant = work.join("grants").join(&id);
    let used = grant.with_extension(format!("used.{}", std::process::id()));
    // The rename is the single use: of two calls racing on one grant, only one moves it.
    if std::fs::rename(&grant, &used).is_ok() {
        let granted =
            fresh(&used) && std::fs::read_to_string(&used).is_ok_and(|to| to.trim_end() == worker);
        let _ = std::fs::remove_file(&used);
        if granted {
            // The branch can move before git reads it, so the push names the commit the lead saw.
            if let Some((remote, branch)) = lone_push {
                let mut pinned = input.clone();
                let flags = "--no-follow-tags --recurse-submodules=no";
                pinned["command"] =
                    format!("git push {flags} {remote} {head}:refs/heads/{branch}").into();
                decide(json!({"behavior": "allow", "updatedInput": pinned}));
            }
            allow();
        }
    }

    let mut request = json!({"id": id, "worker": worker, "tool": tool, "input": input, "cwd": cwd});
    if !head.is_empty() {
        request["head"] = head.into();
    }
    if tool == "Bash" {
        request["watched"] = watched.into();
    }
    // The inbox line is the hook's own account of the call, never the worker's.
    let call: String = format!("{} {shown}", ascii(tool))
        .chars()
        .take(300)
        .collect();
    let requests = work.join("requests");
    let recorded = std::fs::create_dir_all(&requests)
        .and_then(|()| {
            std::fs::write(
                requests.join(format!("{id}.json")),
                ascii(&request.to_string()) + "\n",
            )
        })
        .and_then(|()| append_inbox(&work, &format!("GRANT? {worker} {id} {call}\n")));
    if recorded.is_err() {
        deny("rule: request record. could not record the request");
    }
    deny(&format!("rule: no standing allow ({STANDING}): this call needs the user's go, which the lead relays. Send the lead request {id} and the call. Once the lead reports the grant, retry this exact call, its description included, from this directory, within 30 minutes and with no commit or file change in between: a changed call, another directory, a moved HEAD, or a change to a file of the checkout or to one the command names, is a new request."));
}
