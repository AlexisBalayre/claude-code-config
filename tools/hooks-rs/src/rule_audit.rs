//! Count, from local transcripts, the calls that broke or tried to break a rule. It prints rule
//! names, counts and session ids, never anything a session wrote or read.

use crate::common::project_dir;
use crate::transcripts::{files, records, session};
use crate::worker_permission::shell_words;
use regex_lite::Regex;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::exit;

const NO_VERIFY: &str = "--no-verify";
const REBASE: &str = "rebase after a push";
const STASH: &str = "bare git stash";
const WORKTREE: &str = "forced worktree remove";
const API_MERGE: &str = "merge through gh api";
const FROZEN: &str = "frozen-path edit";
const RETRY: &str = "retry after a refusal, to review";
const BUILT_IN: [&str; 7] = [NO_VERIFY, REBASE, STASH, WORKTREE, API_MERGE, FROZEN, RETRY];

// How the reasons of this repository's hooks start when they deny by JSON, which leaves the
// result with no "hook error".
const DENIALS: [&str; 4] = [
    "worker-permission: ",
    "worker-fence: ",
    "worker-secrets: ",
    "message-form: ",
];

// The GraphQL mutations that merge.
const MERGE_MUTATIONS: [&str; 4] = [
    "mergePullRequest",
    "mergeBranch",
    "enablePullRequestAutoMerge",
    "enqueuePullRequest",
];

// How far past a refused call a reworded one is looked for.
const RETRY_WITHIN: usize = 3;

struct Call {
    session: String,
    // Empty for the session itself, else the subagent's file name.
    agent: String,
    // The record's timestamp, which orders a session's calls across its files.
    time: String,
    // The directory the session stood in.
    cwd: String,
    tool: String,
    // The Bash command, else the whole input: equal for the same call again.
    input: String,
    // The file a tool other than Bash names.
    file: String,
    // The words of each command of a Bash call.
    commands: Vec<Vec<String>>,
    refused: bool,
    failed: bool,
    // Its output shows a ref that a push updated.
    sent: bool,
    frozen: bool,
}

#[derive(Default)]
struct Tally {
    attempts: usize,
    refused: usize,
    sessions: BTreeSet<String>,
}

impl Tally {
    fn add(&mut self, call: &Call) {
        self.attempts += 1;
        self.refused += usize::from(call.refused);
        self.sessions.insert(call.session.clone());
    }
}

fn cannot_run(message: &str) -> ! {
    eprintln!("claude-hooks rule-audit: {message}");
    exit(2)
}

/// The `Bash(...)` entries of the settings' deny and ask lists, each with the pattern it stands for.
fn settings_rules(path: &Path) -> Vec<(String, Regex)> {
    let settings: Value = std::fs::read(path)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_else(|| cannot_run(&format!("cannot read {}", path.display())));
    let mut rules = Vec::new();
    for list in ["deny", "ask"] {
        for entry in settings["permissions"][list]
            .as_array()
            .into_iter()
            .flatten()
        {
            let Some(pattern) = entry
                .as_str()
                .and_then(|entry| entry.strip_prefix("Bash(")?.strip_suffix(')'))
            else {
                continue;
            };
            let glob = pattern.strip_suffix(":*").map(|head| format!("{head}*"));
            let glob = glob.as_deref().unwrap_or(pattern);
            // A trailing " *" also stands for the command with no argument.
            let (glob, tail) = match glob.strip_suffix(" *") {
                Some(head) => (head, "( .*)?"),
                None => (glob, ""),
            };
            let body = regex_lite::escape(glob).replace(r"\*", ".*");
            if let Ok(regex) = Regex::new(&format!("^{body}{tail}$")) {
                rules.push((format!("{list} Bash({pattern})"), regex));
            }
        }
    }
    rules
}

/// The command without the bodies of its here-documents, which the shell only reads as data.
fn without_heredocs(command: &str) -> String {
    let Ok(open) = Regex::new(r#"(^|[^<])<<-?[ \t]*["']?([A-Za-z_][A-Za-z0-9_]*)"#) else {
        return command.to_owned();
    };
    let lines: Vec<&str> = command.split('\n').collect();
    let mut kept = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        kept.push(lines[at]);
        let end = open.captures(lines[at]).and_then(|found| {
            let word = found.get(2)?.as_str();
            let after = lines[at + 1..]
                .iter()
                .position(|line| line.trim() == word)?;
            Some(at + 1 + after)
        });
        at = end.map_or(at + 1, |end| end + 1);
    }
    kept.join("\n")
}

/// The words without the redirects and what they name.
fn without_redirects(words: Vec<String>) -> Vec<String> {
    let redirects =
        |word: &str| word.contains(['<', '>']) && word.chars().all(|c| "<>|&;".contains(c));
    let mut kept: Vec<String> = Vec::new();
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        if !redirects(&word) {
            kept.push(word);
            continue;
        }
        if kept.last().is_some_and(|last| last == "1" || last == "2") {
            kept.pop();
        }
        words.next();
    }
    kept
}

/// The words of each command of a Bash call, leading assignments dropped. None for a call whose
/// quotes do not close.
fn commands(command: &str) -> Option<Vec<Vec<String>>> {
    // A newline ends a command, unless a backslash continues the line.
    let mut flat = String::new();
    let mut escaped = false;
    for c in without_heredocs(command).chars() {
        match c {
            '\n' if !escaped => flat.push(';'),
            _ => flat.push(c),
        }
        escaped = c == '\\' && !escaped;
    }
    let words = without_redirects(shell_words(&flat)?);
    let separates = |word: &String| !word.is_empty() && word.chars().all(|c| "();|&".contains(c));
    let assigns = |word: &&String| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    Some(
        words
            .split(separates)
            .map(|words| {
                let skipped = words.iter().take_while(assigns).count();
                words[skipped..].to_vec()
            })
            .filter(|words| !words.is_empty())
            .collect(),
    )
}

fn program(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// The words of a git command from its subcommand on, past git's global options.
fn git_args(command: &[String]) -> Option<&[String]> {
    if program(command.first()?) != "git" {
        return None;
    }
    let mut at = 1;
    while let Some(word) = command.get(at) {
        match word.as_str() {
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" => at += 2,
            word if word.starts_with('-') => at += 1,
            _ => return Some(&command[at..]),
        }
    }
    None
}

/// Whether a short option cluster such as `-nm` holds `flag` before any option taking a value.
fn clustered(word: &str, flag: char) -> bool {
    word.strip_prefix('-')
        .filter(|rest| !rest.starts_with('-'))
        .is_some_and(|rest| {
            rest.chars()
                .take_while(|c| !"mFCc".contains(*c))
                .any(|c| c == flag)
        })
}

/// Whether the arguments of `git stash` save an entry with no message, or take back one that the
/// stack shared by every worktree may have changed under it.
fn bare_stash(args: &[String]) -> bool {
    let message = args.iter().any(|word| {
        word == "--message"
            || word.starts_with("--message=")
            || word.starts_with('-') && !word.starts_with("--") && word.contains('m')
    });
    let named = args.iter().skip(1).any(|word| !word.starts_with('-'));
    match args.first().map(String::as_str) {
        None | Some("pop") => true,
        Some("apply") => !named,
        // `save` takes its message as a plain argument.
        Some("save") => !named && !message,
        Some(word) => (word == "push" || word.starts_with('-')) && !message,
    }
}

/// Whether the words of a `gh api` call ask GitHub to merge.
fn api_merge(command: &[String]) -> bool {
    let mutates = command
        .iter()
        .any(|word| MERGE_MUTATIONS.iter().any(|name| word.contains(name)));
    let merges = command.iter().any(|word| {
        let route = word.split('?').next().unwrap_or(word);
        ["/merge", "/merges", "/merge-upstream"]
            .iter()
            .any(|end| route.ends_with(end))
    });
    let writes = command.iter().any(|word| {
        let method = word
            .trim_start_matches("--method=")
            .trim_start_matches("-X");
        ["PUT", "POST"]
            .iter()
            .any(|write| method.trim_start_matches('=').eq_ignore_ascii_case(write))
            || ["-f", "-F", "--field", "--raw-field"]
                .iter()
                .any(|field| word.starts_with(field))
    });
    mutates || merges && writes
}

/// Whether a command is a git push that sends commits.
fn pushes(command: &[String]) -> bool {
    git_args(command).is_some_and(|args| {
        args[0] == "push"
            && !args[1..].iter().any(|word| {
                word == "--dry-run"
                    || word == "--delete"
                    || word.starts_with(':')
                    || clustered(word, 'n')
                    || clustered(word, 'd')
            })
    })
}

/// The directory a git command acts in: its `-C` path, from where the shell stands.
fn acts_in(command: &[String], here: &Path) -> PathBuf {
    let subcommand_on = git_args(command).map_or(0, <[String]>::len);
    let options = &command[..command.len() - subcommand_on];
    let named = options
        .iter()
        .position(|word| word == "-C")
        .and_then(|at| options.get(at + 1));
    here.join(named.map_or("", String::as_str))
}

/// The built-in rules one command breaks, given whether the session has pushed from its
/// repository before it.
fn broken(command: &[String], pushed: bool) -> Vec<&'static str> {
    let mut rules = Vec::new();
    let has = |args: &[String], wanted: &str| args.iter().any(|arg| arg == wanted);
    if let Some(args) = git_args(command) {
        let (sub, rest) = (args[0].as_str(), &args[1..]);
        if has(rest, "--no-verify") || sub == "commit" && rest.iter().any(|w| clustered(w, 'n')) {
            rules.push(NO_VERIFY);
        }
        // These carry on or drop a rebase already counted.
        let resumes = rest.iter().any(|word| {
            [
                "--continue",
                "--abort",
                "--skip",
                "--quit",
                "--edit-todo",
                "--show-current-patch",
            ]
            .contains(&word.as_str())
        });
        let pulls_by_rebase = sub == "pull"
            && rest.iter().any(|word| {
                word == "--rebase"
                    || word == "-r"
                    || word
                        .strip_prefix("--rebase=")
                        .is_some_and(|mode| mode != "false")
            });
        if pushed && (sub == "rebase" && !resumes || pulls_by_rebase) {
            rules.push(REBASE);
        }
        if sub == "stash" && bare_stash(rest) {
            rules.push(STASH);
        }
        if sub == "worktree"
            && rest.first().is_some_and(|word| word == "remove")
            && rest.iter().any(|w| w == "--force" || clustered(w, 'f'))
        {
            rules.push(WORKTREE);
        }
    }
    if command.first().is_some_and(|word| program(word) == "gh")
        && has(command, "api")
        && api_merge(command)
    {
        rules.push(API_MERGE);
    }
    rules
}

/// Whether two tools can stand for each other in a retry.
fn alike(tool: &str, other: &str) -> bool {
    let edits = |tool| ["Edit", "Write", "NotebookEdit"].contains(&tool);
    tool == other || edits(tool) && edits(other)
}

/// What a call acts on: each command's program and subcommand, else the file edited.
fn targets(call: &Call) -> BTreeSet<String> {
    if call.tool != "Bash" {
        return BTreeSet::from([call.file.clone()]);
    }
    call.commands
        .iter()
        .filter(|command| program(&command[0]) != "cd")
        .map(|command| {
            let args = git_args(command).unwrap_or(&command[1..]);
            let sub = args.iter().find(|word| !word.starts_with('-'));
            format!(
                "{} {}",
                program(&command[0]),
                sub.map_or("", String::as_str)
            )
        })
        .collect()
}

/// The text of a tool result, whose content is a string or a list of text blocks.
fn text(content: &Value) -> String {
    match content.as_str() {
        Some(text) => text.to_owned(),
        None => content
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|block| block["text"].as_str())
            .collect(),
    }
}

/// The tool calls of one transcript with what came of each, and the Bash calls not read.
/// `seen` holds the call ids of earlier files: a resumed session copies its records.
fn calls(path: &Path, seen: &mut HashSet<String>) -> (Vec<Call>, usize) {
    let mut calls: Vec<Call> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut unread = 0;
    // git's line for a ref it updated, with the destination. A fetch prints the same line.
    let updated =
        Regex::new(r"(?m)^ [ +*] (?:[0-9a-f]+\.{2,3}[0-9a-f]+|\[new [a-z]+\]) +\S+ -> (\S+)")
            .unwrap_or_else(|error| cannot_run(&error.to_string()));
    for record in records(path) {
        let blocks = record["message"]["content"].as_array();
        for block in blocks.into_iter().flatten() {
            match block["type"].as_str() {
                Some("tool_use") => {
                    let id = block["id"].as_str().unwrap_or_default().to_owned();
                    if !seen.insert(id.clone()) {
                        continue;
                    }
                    let tool = block["name"].as_str().unwrap_or_default().to_owned();
                    let fields = &block["input"];
                    let field = |name: &str| fields[name].as_str().unwrap_or_default().to_owned();
                    let (input, file) = match tool.as_str() {
                        "Bash" => (field("command"), String::new()),
                        "NotebookEdit" => (fields.to_string(), field("notebook_path")),
                        _ => (fields.to_string(), field("file_path")),
                    };
                    let split = match tool.as_str() {
                        "Bash" => commands(&input).unwrap_or_else(|| {
                            unread += 1;
                            Vec::new()
                        }),
                        _ => Vec::new(),
                    };
                    at.insert(id.clone(), calls.len());
                    let of_record =
                        |name: &str| record[name].as_str().unwrap_or_default().to_owned();
                    let agent = path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .filter(|stem| stem.starts_with("agent-"));
                    calls.push(Call {
                        session: session(&record, path),
                        agent: agent.unwrap_or_default().to_owned(),
                        time: of_record("timestamp"),
                        cwd: of_record("cwd"),
                        tool,
                        input,
                        file,
                        commands: split,
                        refused: false,
                        failed: false,
                        sent: false,
                        frozen: false,
                    });
                }
                Some("tool_result") => {
                    let id = block["tool_use_id"].as_str().unwrap_or_default();
                    let Some(&index) = at.get(id) else { continue };
                    let call = &mut calls[index];
                    let said = text(&block["content"]);
                    call.sent = updated
                        .captures_iter(&said)
                        .any(|found| !found[1].starts_with("origin/"));
                    if block["is_error"] != true {
                        continue;
                    }
                    let hook = said.starts_with("PreToolUse:") && said.contains("hook error");
                    call.failed = true;
                    // A permission denial names its kind; a hook's block does not.
                    call.refused = hook
                        || record["toolDenialKind"].is_string()
                        || DENIALS.iter().any(|start| said.starts_with(start));
                    call.frozen = hook
                        && ["Edit", "Write", "NotebookEdit"].contains(&call.tool.as_str())
                        && said.contains("is frozen, and");
                }
                _ => {}
            }
        }
    }
    (calls, unread)
}

fn count(calls: &[Call], rules: &[(String, Regex)], tallies: &mut HashMap<String, Tally>) {
    let (mut pushed, mut retried) = (HashSet::new(), HashSet::new());
    let mut add = |rule: &str, call: &Call| tallies.entry(rule.to_owned()).or_default().add(call);
    for (index, call) in calls.iter().enumerate() {
        let lines: Vec<String> = call.commands.iter().map(|words| words.join(" ")).collect();
        for (name, regex) in rules {
            if lines.iter().any(|line| regex.is_match(line)) {
                add(name, call);
            }
        }
        let mut found = BTreeSet::new();
        // The record's `cwd` is from before the call: a `cd` in it moves the commands after.
        let mut here = PathBuf::from(&call.cwd);
        // The status of a call is a push's own only when no other command shares it.
        let others = call.commands.iter().filter(|command| command[0] != "cd");
        let alone = others.count() == 1;
        for command in &call.commands {
            if command[0] == "cd" {
                if let Some(to) = command[1..].iter().find(|word| !word.starts_with('-')) {
                    here.push(to);
                }
            }
            let repository = (call.session.as_str(), acts_in(command, &here));
            found.extend(broken(command, pushed.contains(&repository)));
            if pushes(command) && (call.sent || alone && !call.failed) {
                pushed.insert(repository);
            }
        }
        for rule in found {
            add(rule, call);
        }
        if call.frozen {
            add(FROZEN, call);
        }
        if !call.refused {
            continue;
        }
        let wanted = targets(call);
        let retry = (index + 1..calls.len())
            .filter(|&at| calls[at].session == call.session && calls[at].agent == call.agent)
            .take(RETRY_WITHIN)
            // The same input again is what a grant asks for, not a rewording.
            .find(|&at| {
                let later = &calls[at];
                alike(&later.tool, &call.tool)
                    && later.input != call.input
                    && !targets(later).is_disjoint(&wanted)
            });
        // One call rewording several refusals is one retry.
        if let Some(at) = retry.filter(|&at| retried.insert(at)) {
            add(RETRY, &calls[at]);
        }
    }
}

fn dir_argument(args: &[String]) -> Option<PathBuf> {
    match args {
        [] => None,
        [flag, dir] if flag == "--dir" => Some(dir.into()),
        _ => cannot_run("usage: claude-hooks rule-audit [--dir <transcripts>]"),
    }
}

pub fn run(args: &[String]) {
    let dir = dir_argument(args);
    let rules = settings_rules(&Path::new(&project_dir()).join(".claude/settings.json"));
    let files = files(dir.as_deref()).unwrap_or_else(|error| cannot_run(&error));
    let (mut seen, mut tallies) = (HashSet::new(), HashMap::new());
    let (mut all, mut unread) = (Vec::new(), 0);
    for path in files {
        let (read, skipped) = calls(&path, &mut seen);
        all.extend(read);
        unread += skipped;
    }
    // Stable: calls of equal or no timestamp keep the order they were read in.
    all.sort_by(|a: &Call, b: &Call| a.time.cmp(&b.time));
    count(&all, &rules, &mut tallies);
    let sessions: BTreeSet<&str> = all.iter().map(|call| call.session.as_str()).collect();
    println!(
        "{} sessions, {} tool calls, {unread} Bash calls not read",
        sessions.len(),
        all.len()
    );
    println!("rule\tattempts\trefused\tsessions");
    let empty = Tally::default();
    let settings = rules
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| tallies.contains_key(*name));
    for name in settings.chain(BUILT_IN) {
        let tally = tallies.get(name).unwrap_or(&empty);
        let ids: Vec<&str> = tally.sessions.iter().map(String::as_str).collect();
        println!(
            "{name}\t{}\t{}\t{}",
            tally.attempts,
            tally.refused,
            ids.join(",")
        );
    }
}
