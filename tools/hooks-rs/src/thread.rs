//! `thread plan|poll|read`: the user's word on a worker's issue or PR. Only a listed account's
//! unedited comment newer than the cutoff counts, and nothing a worker can write says otherwise:
//! the plan record and the cutoff are under `logs/`, which every worker is denied.

use crate::app_token::{app_id, token, RENEWER, USE_WITHIN};
use crate::common::{
    agent_work, append_inbox, in_worker, pin_repository, pinned, read_nofollow, write_nofollow,
    Config,
};
use crate::post::review_ask;
use crate::ready_check::{clean, head_approval, logins, parsed};
use crate::worker_launch::origin_slug;
use crate::worker_permission::{leading_issue, ticket_id};
use serde_json::{json, Value};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

const LABEL: &str = "needs-answer";
/// The approvers and the time from which their comments count, under the state directory.
const SINCE: &str = "logs/threads/since";
const COMMENT_FIELDS: &str = "id body createdAt lastEditedAt editor{login} authorAssociation \
    author{__typename login}";

/// The logins `GITHUB_APPROVERS` lists, sorted and lowercased, or none with the App off. The
/// main checkout's own profile alone: an environment variable names nobody.
pub(crate) fn approvers(config: &Config) -> Vec<String> {
    if app_id(config).is_none() {
        return Vec::new();
    }
    let mut logins = logins(config.own("GITHUB_APPROVERS").unwrap_or_default());
    logins.sort();
    logins.dedup();
    logins
}

/// Forget the cutoff while the setting is off: agents may have posted on the user's login.
pub(crate) fn forget_cutoff(work: &Path) {
    let _ = std::fs::remove_file(work.join(SINCE));
}

fn record_path(work: &Path, issue: &str) -> PathBuf {
    work.join("logs/threads").join(issue)
}

/// The issue of the worktree `issue-<issue>` or `issue-<issue>-<slug>`, or of its branch.
fn worktree_issue(name: &str) -> Option<&str> {
    let name = name.rsplit('/').next()?;
    name.strip_prefix("issue-").and_then(leading_issue)
}

/// Drop the plan record of the worker branch's issue, so that an old `/approve-plan` approves
/// nothing for a later worker. A plan posted for the issue's other worktree stays.
pub(crate) fn drop_record(work: &Path, branch: &str) {
    let Some(issue) = worktree_issue(branch) else {
        return;
    };
    let path = record_path(work, issue);
    let record = read_nofollow(&path).and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let worktree = record
        .as_ref()
        .and_then(|record| record["worktree"].as_str());
    if worktree.is_none_or(|worktree| Some(worktree) == branch.rsplit('/').next()) {
        let _ = std::fs::remove_file(path);
    }
}

struct Thread {
    main: PathBuf,
    work: PathBuf,
    config: Config,
    approvers: Vec<String>,
    slug: String,
}

fn gh(args: &[&str], token: Option<&str>) -> Result<Value, String> {
    let mut command = Command::new("gh");
    command.args(args).envs(pinned()).env_remove("GH_HOST");
    if let Some(token) = token {
        command.env("GH_TOKEN", token);
    }
    parsed(args, command.output())
}

/// Whether a listed person wrote the comment, edited or not.
fn listed(comment: &Value, approvers: &[String]) -> bool {
    let author = &comment["author"];
    let login = author["login"].as_str().unwrap_or_default().to_lowercase();
    let association = comment["authorAssociation"].as_str().unwrap_or_default();
    author["__typename"] == "User"
        && approvers.contains(&login)
        && ["OWNER", "MEMBER", "COLLABORATOR"].contains(&association)
}

fn edited(comment: &Value) -> bool {
    !comment["lastEditedAt"].is_null() || !comment["editor"].is_null()
}

fn body(comment: &Value) -> &str {
    comment["body"].as_str().unwrap_or_default()
}

fn at(comment: &Value) -> &str {
    comment["createdAt"].as_str().unwrap_or_default()
}

/// Whether the comment is a command that already has its own meaning.
fn command_of_its_own(comment: &Value) -> bool {
    let body = body(comment).trim();
    review_ask(body) || head_approval(body).is_some()
}

fn mentions(text: &str, approvers: &[String]) -> bool {
    let text = text.to_lowercase();
    approvers.iter().any(|login| {
        let mention = format!("@{login}");
        text.match_indices(&mention).any(|(start, _)| {
            !text[start + mention.len()..]
                .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-')
        })
    })
}

/// Whether the character shows nothing or reorders the text around it: a control, a line
/// separator or a default-ignorable.
fn unseen(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// The comment that posts `plan`: the mentions, then the plan in a fence it cannot close, so that
/// GitHub shows every character the user approves.
fn literal(plan: &str, approvers: &[String]) -> Result<String, String> {
    let plan = plan.replace("\r\n", "\n");
    if let Some(found) = plan.chars().find(|c| unseen(*c)) {
        return Err(format!(
            "the plan holds U+{:04X}, which the user would not see",
            u32::from(found)
        ));
    }
    let longest = plan.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let logins = approvers.join(" @");
    let plan = plan.trim_end_matches('\n');
    if plan.trim().is_empty() {
        return Err("the plan is empty".into());
    }
    Ok(format!("@{logins}\n\n{fence}text\n{plan}\n{fence}\n"))
}

impl Thread {
    fn open() -> Result<Thread, String> {
        if in_worker() {
            return Err("a worker reads and posts no user's word".into());
        }
        pin_repository("thread");
        let main = Config::main_checkout(Path::new(".")).ok_or("not in a repository")?;
        let config = Config::load(&main);
        let approvers = approvers(&config);
        if approvers.is_empty() {
            return Err("GITHUB_APPROVERS or GITHUB_APP_ID is unset, so no comment counts".into());
        }
        let work = agent_work(&main).ok_or("no state directory: set AGENT_WORK")?;
        let slug = origin_slug(&main)?;
        Ok(Thread {
            main,
            work,
            config,
            approvers,
            slug,
        })
    }

    /// The time the listed accounts' comments count from, None for another list's.
    fn cutoff(&self) -> Option<String> {
        let text = read_nofollow(&self.work.join(SINCE))?;
        let (logins, time) = text.trim_end().split_once('\n')?;
        (logins == self.approvers.join(" ") && !time.is_empty()).then(|| time.to_owned())
    }

    fn start_cutoff(&self) -> Result<String, String> {
        let now = Command::new("date")
            .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
            .output()
            .map_err(|error| format!("date: {error}"))?;
        let now = String::from_utf8_lossy(&now.stdout).trim().to_owned();
        let path = self.work.join(SINCE);
        std::fs::create_dir_all(self.work.join("logs/threads"))
            .and_then(|()| {
                let text = format!("{}\n{now}\n", self.approvers.join(" "));
                write_nofollow(&path, text.as_bytes())
            })
            .map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(now)
    }

    /// Each worker's issue key with the number of its GitHub issue, unless a tracker holds the
    /// ticket, and of its PRs: a reply may follow the last poll of an open one.
    fn threads(&self) -> Result<Vec<(String, u64)>, String> {
        let entries = match std::fs::read_dir(self.main.join(".worktrees")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!(".worktrees: {error}")),
        };
        let mut names: Vec<String> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| worktree_issue(name).is_some())
            .collect();
        names.sort();
        let prefix = self.config.get("WORKTREE_BRANCH_PREFIX");
        let prefix = Some(prefix.as_str()).filter(|p| !p.is_empty());
        let prefix = prefix.unwrap_or("feature");
        let mut threads = Vec::new();
        for name in &names {
            let key = worktree_issue(name).unwrap_or_default();
            if ticket_id(&self.config, key).is_none() {
                threads.extend(key.parse().ok().map(|number| (key.to_owned(), number)));
            }
            let branch = format!("{prefix}/{name}");
            let prs = gh(
                &[
                    "pr",
                    "list",
                    "--state",
                    "all",
                    "--head",
                    &branch,
                    "-R",
                    &self.slug,
                    "--limit",
                    "100",
                    "--json",
                    "number,headRefName,isCrossRepository",
                ],
                None,
            )?;
            let own = prs.as_array().into_iter().flatten().filter(|pr| {
                pr["isCrossRepository"] == false && pr["headRefName"] == branch.as_str()
            });
            threads.extend(own.filter_map(|pr| Some((key.to_owned(), pr["number"].as_u64()?))));
        }
        // An issue's two worktrees are one thread.
        threads.sort();
        threads.dedup();
        Ok(threads)
    }

    fn graphql(&self, query: &str, fields: &[(&str, &str)]) -> Result<Value, String> {
        let mut args = vec!["api".to_owned(), "graphql".to_owned()];
        args.extend(["-f".to_owned(), format!("query={query}")]);
        for (name, value) in fields {
            // Only a number is typed: `-F` would read `@file` in any other value.
            let flag = if *name == "number" { "-F" } else { "-f" };
            args.extend([flag.to_owned(), format!("{name}={value}")]);
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        gh(&args, None)
    }

    /// The comment `id`, null when GitHub holds none: it fails that query.
    fn comment(&self, id: &str) -> Result<Value, String> {
        let query = format!(
            "query($id:ID!){{node(id:$id){{... on IssueComment{{{COMMENT_FIELDS} \
             issue{{number}} repository{{nameWithOwner}}}}}}}}"
        );
        match self.graphql(&query, &[("id", id)]) {
            Err(error) if error.contains("Could not resolve to a node") => Ok(Value::Null),
            found => Ok(found?["data"]["node"].take()),
        }
    }

    fn bot_token(&self) -> Result<String, String> {
        app_id(&self.config)
            .and_then(|id| token(&self.main, &self.work, &id, USE_WITHIN))
            .ok_or_else(|| {
                format!(
                    "the bot's token is stale, missing or for another App or repository; {RENEWER}"
                )
            })
    }

    fn plan(&self, worktree: &str, file: &str) -> Result<(), String> {
        let key = worktree_issue(worktree).filter(|_| {
            !worktree.contains('/') && self.main.join(".worktrees").join(worktree).is_dir()
        });
        let key = key.ok_or("name the worker's worktree, issue-<N> or issue-<N>-<slug>")?;
        if ticket_id(&self.config, key).is_some() {
            return Err("the ticket is another tracker's: approve the plan in the terminal".into());
        }
        let path = std::fs::canonicalize(file).map_err(|error| format!("{file}: {error}"))?;
        // A worker's sandbox denies the state directory outside handoffs/, so no worker can
        // change a copy there after the lead's audit.
        let work = std::fs::canonicalize(&self.work)
            .map_err(|error| format!("{}: {error}", self.work.display()))?;
        if !path.starts_with(&work) || path.starts_with(work.join("handoffs")) {
            return Err(format!(
                "a worker can write that file: post your audited copy from below {}, outside \
                 handoffs/",
                work.display()
            ));
        }
        if std::fs::metadata(&path).is_ok_and(|found| found.is_file() && found.nlink() > 1) {
            return Err(format!(
                "{file} has a second hard link, which a worker may write"
            ));
        }
        let text = read_nofollow(&path).ok_or_else(|| format!("{file}: unreadable"))?;
        if let Some(kind) = crate::audit::leak_kind(&text) {
            return Err(format!("the plan holds a {kind}"));
        }
        let body = format!("body={}", literal(&text, &self.approvers)?);
        let endpoint = format!("repos/{}/issues/{key}/comments", self.slug);
        let token = self.bot_token()?;
        // Gone before the post, so that a half failure leaves no older plan approvable.
        let record_file = record_path(&self.work, key);
        match std::fs::remove_file(&record_file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{}: {error}", record_file.display()))
            }
            _ => {}
        }
        // What GitHub answers is what was posted: a second read could be an edited text.
        let posted = gh(&["api", &endpoint, "-f", &body], Some(&token))?;
        let (Some(id), Some(created), Some(body)) = (
            posted["node_id"].as_str(),
            posted["created_at"].as_str(),
            posted["body"].as_str(),
        ) else {
            return Err("GitHub answered no comment".into());
        };
        // The record is the issue's: this tells the lead which of its workers was approved.
        let record = json!({"id": id, "createdAt": created, "body": body, "worktree": worktree});
        std::fs::create_dir_all(self.work.join("logs/threads"))
            .and_then(|()| write_nofollow(&record_file, record.to_string().as_bytes()))
            .map_err(|error| format!("{}: {error}", record_file.display()))?;
        println!("thread: plan {id} posted and recorded for {worktree} on #{key}");
        Ok(())
    }

    fn poll(&self) -> Result<(), String> {
        let cutoff = match self.cutoff() {
            Some(cutoff) => cutoff,
            None => self.start_cutoff()?,
        };
        let threads = self.threads()?;
        if threads.is_empty() {
            return Ok(());
        }
        let token = self.bot_token()?;
        let viewer = gh(
            &["api", "graphql", "-f", "query={viewer{login}}"],
            Some(&token),
        )?;
        let bot = viewer["data"]["viewer"]["login"]
            .as_str()
            .ok_or("GitHub names no login for the bot")?;
        // An author's login drops the `[bot]` the viewer's keeps.
        let bot = bot.trim_end_matches("[bot]");
        let mut failed = Vec::new();
        for (key, number) in threads {
            if let Err(error) = self.poll_one(&key, number, &cutoff, bot, &token) {
                failed.push(format!("#{number}: {error}"));
            }
        }
        match failed.is_empty() {
            true => Ok(()),
            false => Err(failed.join("; ")),
        }
    }

    fn poll_one(
        &self,
        key: &str,
        number: u64,
        cutoff: &str,
        bot: &str,
        token: &str,
    ) -> Result<(), String> {
        let (owner, name) = self.slug.split_once('/').ok_or("origin has no owner")?;
        let fields = format!(
            "labels(first:100){{nodes{{name}}}} comments(last:100){{nodes{{{COMMENT_FIELDS}}}}}"
        );
        let query = format!(
            "query($owner:String!,$name:String!,$number:Int!){{repository(owner:$owner,name:$name)\
             {{issueOrPullRequest(number:$number){{... on Issue{{{fields}}} \
             ... on PullRequest{{{fields}}}}}}}}}"
        );
        let number_text = number.to_string();
        let found = self.graphql(
            &query,
            &[("owner", owner), ("name", name), ("number", &number_text)],
        );
        let found = match found {
            // A worktree whose number is no issue here has nothing to report.
            Err(error) if error.contains("Could not resolve") => return Ok(()),
            found => found?,
        };
        let thread = &found["data"]["repository"]["issueOrPullRequest"];
        let comments = thread["comments"]["nodes"].as_array();
        let comments: Vec<&Value> = comments
            .into_iter()
            .flatten()
            .filter(|comment| !command_of_its_own(comment))
            .collect();
        let replies: Vec<&Value> = comments
            .iter()
            .copied()
            .filter(|comment| listed(comment, &self.approvers))
            .collect();
        let counted: Vec<&Value> = replies
            .iter()
            .copied()
            .filter(|comment| at(comment) >= cutoff)
            .collect();
        self.report(key, number, &counted)?;
        // The label takes the whole thread: a new cutoff answers no question.
        let asked = comments
            .iter()
            .filter(|comment| {
                let author = &comment["author"];
                author["__typename"] == "Bot"
                    && author["login"]
                        .as_str()
                        .is_some_and(|login| login.trim_end_matches("[bot]") == bot)
                    && mentions(body(comment), &self.approvers)
            })
            .max_by_key(|comment| at(comment));
        // Only a login the question mentions answers it.
        let waits = asked.is_some_and(|asked| {
            !replies.iter().any(|reply| {
                let login = reply["author"]["login"].as_str().unwrap_or_default();
                at(reply) >= at(asked) && mentions(body(asked), &[login.to_lowercase()])
            })
        });
        let labels = thread["labels"]["nodes"].as_array();
        let labelled = labels.is_some_and(|labels| labels.iter().any(|l| l["name"] == LABEL));
        if waits == labelled {
            return Ok(());
        }
        let endpoint = format!("repos/{}/issues/{number}/labels", self.slug);
        // Adding a label that does not exist creates it.
        let added = format!("labels[]={LABEL}");
        let removed = format!("{endpoint}/{LABEL}");
        let args: &[&str] = if waits {
            &["api", &endpoint, "-f", &added]
        } else {
            &["api", "-X", "DELETE", &removed]
        };
        gh(args, Some(token)).map(drop)
    }

    /// One inbox line per comment not reported yet, never its text: the inbox also carries what
    /// workers write, and is never the user's word.
    fn report(&self, key: &str, number: u64, replies: &[&Value]) -> Result<(), String> {
        let path = self.work.join("lead-inbox.txt");
        let seen = std::fs::read(&path).unwrap_or_default();
        let seen = String::from_utf8_lossy(&seen);
        let new: String = replies
            .iter()
            .filter_map(|comment| comment["id"].as_str())
            .map(|id| clean(&format!("COMMENT {key} {number} {id}")) + "\n")
            .filter(|line| !seen.split_inclusive('\n').any(|old| old == line))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        append_inbox(&self.work, &new).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// What the comment says for the user. `APPROVED` is only ever the first line: every line of
    /// a reply is quoted.
    fn read(&self, key: &str, number: &str, id: &str) -> Result<String, String> {
        let cutoff = self
            .cutoff()
            .ok_or("no cutoff for this list: the watch's first poll writes it")?;
        let number: u64 = number.parse().map_err(|_| "the thread is its number")?;
        if !self.threads()?.contains(&(key.to_owned(), number)) {
            return Err(format!("#{number} is no thread of the worker on {key}"));
        }
        let comment = self.comment(id)?;
        let slug = comment["repository"]["nameWithOwner"].as_str();
        if comment["issue"]["number"] != number
            || !slug.is_some_and(|slug| slug.eq_ignore_ascii_case(&self.slug))
        {
            return Err(format!("no such comment on #{number}"));
        }
        if !listed(&comment, &self.approvers) {
            return Err("no listed account wrote it: it is not the user's word".into());
        }
        if edited(&comment) {
            return Err("it was edited: ask the user for a new comment".into());
        }
        if at(&comment) < cutoff.as_str() {
            return Err("it is older than the cutoff".into());
        }
        if body(&comment).trim() == "/approve-plan" {
            return self.approved(key, number, &comment);
        }
        let login = comment["author"]["login"].as_str().unwrap_or_default();
        let lines: Vec<String> = body(&comment).split('\n').map(clean).collect();
        let lines = lines.join("\n> ");
        Ok(format!("REPLY by {login} on #{number}\n> {lines}"))
    }

    fn approved(&self, key: &str, number: u64, comment: &Value) -> Result<String, String> {
        if key.parse() != Ok(number) || ticket_id(&self.config, key).is_some() {
            return Err("/approve-plan counts on the worker's issue only".into());
        }
        let record = read_nofollow(&record_path(&self.work, key))
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .ok_or("no plan is recorded for this issue")?;
        let id = record["id"].as_str().ok_or("the plan record holds no id")?;
        if at(&record).is_empty() || at(comment) <= at(&record) {
            return Err("it is older than the newest plan".into());
        }
        let plan = self.comment(id)?;
        if plan.is_null() || edited(&plan) || plan["body"] != record["body"] {
            return Err("the plan was deleted or edited: post it again".into());
        }
        let worktree = record["worktree"].as_str();
        let worktree = worktree.ok_or("the plan record names no worktree")?;
        Ok(format!("APPROVED {} {}", clean(id), clean(worktree)))
    }
}

pub fn run(args: &[String]) {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["plan", worktree, file] => Thread::open().and_then(|thread| thread.plan(worktree, file)),
        ["poll"] => Thread::open().and_then(|thread| thread.poll()),
        ["read", issue, number, id] => Thread::open()
            .and_then(|thread| thread.read(issue, number, id))
            .map(|text| println!("{text}")),
        _ => Err(
            "usage: claude-hooks thread plan <worktree> <file> | poll | \
                  read <issue> <number> <comment-id>"
                .into(),
        ),
    };
    if let Err(message) = done {
        eprintln!("thread: {message}");
        exit(2)
    }
}
