use crate::common::{admin_dir, agent_work, git, Config};
use crate::pinned::{self, Merge, Pinned};
use crate::ready_check::{
    clean, dislike_logins, evaluate, gh_json, head_state, sha7, small_skip_set, waived_branches,
    PR_FIELDS,
};
use crate::worker_permission::fresh;
use crate::worker_tree;
use regex_lite::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::{Display, Formatter};
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::{exit, Stdio};
use std::sync::OnceLock;

// Enough to keep a dozen PRs to a few seconds, and far under GitHub's cap on one user's
// concurrent requests.
const PARALLEL: usize = 8;

/// `(worker, sent-file key, message)` for one owner behind on a review.
type Notice = [String; 3];

struct Statuses {
    /// Each worker's newest STATUS line, as `(time, line)`.
    newest: BTreeMap<String, (String, String)>,
    /// `(pr, worker)` to the time of that worker's newest line leading with `#<pr>`.
    leads: BTreeMap<(String, String), String>,
}

impl Statuses {
    // A worker may keep appending to an earlier day's file, so the time inside each line
    // decides which is newest, never the file it sits in.
    fn read(handoffs: &Path) -> Statuses {
        let handoff =
            Regex::new(r"^\d{4}-\d{2}-\d{2}-([a-z][a-z0-9]*-(?:[A-Za-z][A-Za-z0-9_]*-)?\d+)\.md$")
                .expect("a pattern");
        // Leading a line with #N is how a worker claims a PR. A mention later in the line,
        // such as waiting for another PR to merge, claims nothing.
        let status = Regex::new(r"^STATUS (\d{4}-\d{2}-\d{2} \d{2}:\d{2})\b(?:: #(\d+)\b)?")
            .expect("a pattern");
        let mut names: Vec<String> = std::fs::read_dir(handoffs)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        let mut statuses = Statuses {
            newest: BTreeMap::new(),
            leads: BTreeMap::new(),
        };
        for name in names {
            let Some(worker) = handoff.captures(&name).map(|found| found[1].to_owned()) else {
                continue;
            };
            let text = std::fs::read(handoffs.join(&name)).unwrap_or_default();
            for line in String::from_utf8_lossy(&text).lines() {
                let Some(found) = status.captures(line) else {
                    continue;
                };
                let at = &found[1];
                // Not strictly newer: of two lines in one minute the later one wins.
                if statuses
                    .newest
                    .get(&worker)
                    .is_none_or(|(seen, _)| at >= seen.as_str())
                {
                    let entry = (at.to_owned(), line.trim().to_owned());
                    statuses.newest.insert(worker.clone(), entry);
                }
                if let Some(pr) = found.get(2) {
                    let lead = statuses
                        .leads
                        .entry((pr.as_str().to_owned(), worker.clone()))
                        .or_default();
                    if at > lead.as_str() {
                        *lead = at.to_owned();
                    }
                }
            }
        }
        statuses
    }

    /// Name each worker whose newest line matches `names`, with that line's time and next step.
    fn owner(&self, names: &str) -> String {
        let names = Regex::new(names).expect("a pattern");
        let next = Regex::new(r"(?i)\bnext:\s*(.+)$").expect("a pattern");
        let owners: Vec<String> = self
            .newest
            .iter()
            .filter(|(_, (_, line))| names.is_match(line))
            .map(|(worker, (at, line))| {
                let step = next.captures(line).and_then(|found| found.get(1));
                let step = step.map_or("-", |step| step.as_str());
                format!("{worker} {at} next: {step}")
            })
            .collect();
        if owners.is_empty() {
            "no STATUS".to_owned()
        } else {
            owners.join("; ")
        }
    }
}

/// The paths of a NUL-separated git listing.
fn paths(listing: &str) -> impl Iterator<Item = &str> {
    listing.split('\0').filter(|path| !path.is_empty())
}

/// List a worktree's uncommitted files without following its `.git` file: its worker can
/// point that at a repository whose config names a command, which git would run here,
/// outside the worker's sandbox.
fn uncommitted(common: &str, worktree: &str) -> Option<Vec<String>> {
    let admin_dir = admin_dir(Path::new(common), Path::new(worktree))?;
    // A gitlink's nested repository is the worker's too, and --ignore-submodules=dirty keeps
    // status out of it whatever the worktree's .gitmodules asks.
    // A relative core.fsmonitor in the lead's config would run a script of the worker's tree.
    // Empty, since before git 2.36 "false" names a hook command. Without renames each entry
    // holds one path, and every untracked file is listed rather than its directory. A status
    // that takes its optional index lock makes the worker's own add or commit fail meanwhile.
    let out = pinned::git()
        .args(["--no-optional-locks", "-c", "core.fsmonitor="])
        .args(["status", "--porcelain", "-z"])
        .args(["--no-renames", "--untracked-files=all"])
        .arg("--ignore-submodules=dirty")
        .current_dir(worktree)
        .env("GIT_DIR", admin_dir)
        .env("GIT_COMMON_DIR", common)
        .env("GIT_WORK_TREE", worktree)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| {
        // Each entry is two status letters and a space before its path.
        paths(&String::from_utf8_lossy(&out.stdout))
            .filter_map(|entry| entry.get(3..))
            .map(str::to_owned)
            .collect()
    })
}

/// What can change a file. Ordered as an overlap row names them: PRs by number, then
/// worktrees by name.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Unit {
    Pr(u64),
    Worktree(String),
}

impl Display for Unit {
    fn fmt(&self, out: &mut Formatter) -> std::fmt::Result {
        match self {
            Unit::Pr(number) => write!(out, "#{number}"),
            Unit::Worktree(name) => write!(out, "wt:{name}"),
        }
    }
}

/// Which open PRs and worktrees change each file.
#[derive(Default)]
struct Overlap {
    files: BTreeMap<String, BTreeSet<Unit>>,
    /// The units some of whose files could not be listed.
    unknown: BTreeSet<Unit>,
}

impl Overlap {
    fn add(&mut self, unit: &Unit, files: Option<impl IntoIterator<Item = String>>) {
        let Some(files) = files else {
            self.unknown.insert(unit.clone());
            return;
        };
        for file in files {
            self.files.entry(file).or_default().insert(unit.clone());
        }
    }

    fn rows(&self) -> Vec<String> {
        let unknown = self
            .unknown
            .iter()
            .map(|unit| format!("overlap: unknown for {unit}"));
        let shared = self
            .files
            .iter()
            .filter(|(_, units)| units.len() > 1)
            .map(|(file, units)| {
                let units: Vec<String> = units.iter().map(Unit::to_string).collect();
                format!("overlap: {file} | {}", units.join(", "))
            });
        unknown.chain(shared).collect()
    }
}

struct Board {
    pinned: Pinned,
    /// The trunk's commit id as origin listed it, so a ref moved during the run changes no row.
    trunk: String,
    statuses: Statuses,
    waived: Vec<String>,
    /// `small_skip_set`, read once, for the first PR that asks.
    small_skip: OnceLock<bool>,
    /// `dislike_logins`, read once, for the first PR with a 👎 to judge.
    dislike_logins: OnceLock<Vec<String>>,
}

impl Board {
    /// Merge `rev` into the trunk in memory: "clean", "conflicts: <paths>" or "failed".
    fn merge(&self, rev: &str) -> String {
        match self.pinned.merge(&self.trunk, rev) {
            Merge::Clean(_) => "clean".to_owned(),
            Merge::Conflicts(_, paths) => format!("conflicts: {}", paths.join(" ")),
            Merge::Failed => "failed".to_owned(),
        }
    }

    /// The PR's row, its state word for the workers' window tree, and who to tell of a review.
    fn pr_row(&self, pr: &Value) -> (String, String, Vec<Notice>, Vec<Action>) {
        let number = pr["number"].as_u64().unwrap_or_default();
        let head = pr["headRefOid"].as_str().unwrap_or_default();
        // gh pr list keeps a PR's oldest 100 reviews and pr view pages them all, so the rounds
        // come from pr view: the board then counts them as ready-check does.
        let mut pr = pr.clone();
        let state = gh_json(&["pr", "view", &number.to_string(), "--json", "reviews"]).and_then(
            |mut view| {
                pr["reviews"] = view["reviews"].take();
                head_state(number, head)
            },
        );
        let pr = &pr;
        let state_read = state.as_ref().unwrap_or(&Value::Null);
        let report = evaluate(
            pr,
            state_read,
            &self.waived,
            &|| *self.small_skip.get_or_init(small_skip_set),
            &|| self.dislike_logins.get_or_init(dislike_logins).clone(),
        );
        let failing: Vec<&str> = report
            .rows
            .iter()
            .filter(|(level, _, _)| *level == "FAIL")
            .map(|(_, check, _)| *check)
            .collect();
        let ready = match &state {
            Err(error) => {
                eprintln!("board: {error}");
                "ready unknown".to_owned()
            }
            Ok(_) if failing.is_empty() => "ready PASS".to_owned(),
            Ok(_) => format!("ready FAIL [{}]", failing.join(",")),
        };
        let ci = match (report.failed, report.pending) {
            _ if state.is_err() => "CI unknown".to_owned(),
            _ if report.checks == 0 => "CI none yet".to_owned(),
            _ if report.green => "CI green".to_owned(),
            (0, 0) => "CI not all read".to_owned(),
            (failed, 0) => format!("CI {failed} failed"),
            (0, pending) => format!("CI {pending} pending"),
            (failed, pending) => format!("CI {failed} failed, {pending} pending"),
        };
        // The tree has room for one word: what most needs a hand comes first.
        let word = match report.importants {
            _ if state.is_err() => "unknown".to_owned(),
            _ if report.failed > 0 => "CI failed".to_owned(),
            _ if pr["isDraft"] == true => "draft".to_owned(),
            _ if report.pending > 0 => "CI pending".to_owned(),
            Some(count) if count > 0 => format!("{count} important"),
            _ if failing.is_empty() => "ready".to_owned(),
            _ => "open".to_owned(),
        };
        let stale = !report.kept && report.newest.as_ref().is_some_and(|(_, oid)| oid != head);
        let review = match (report.rounds, report.importants) {
            (0, _) => "review none".to_owned(),
            (rounds, _) if stale => format!("review r{rounds} (stale)"),
            (rounds, None) => format!("review r{rounds} (no verdict)"),
            (rounds, Some(count)) => format!("review r{rounds}, {count} important"),
        };

        let (mut tag, mut notices) = (String::new(), Vec::new());
        if let Some((at, oid)) = &report.newest {
            // GitHub's `2026-10-29T10:00:00Z`, cut to the `2026-10-29 10:00` of a STATUS
            // line: workers write theirs in UTC too.
            let posted = at.get(..16).unwrap_or(at).replace('T', " ");
            let clock = format!("{}Z", posted.rsplit(' ').next().unwrap_or_default());
            let pr = number.to_string();
            let leads = || {
                self.statuses
                    .leads
                    .iter()
                    .filter(|((lead, _), _)| *lead == pr)
            };
            // Ownership follows the latest claim: whoever last led a line with this PR owns
            // it, with anyone who did so in that same minute, and earlier claimants are
            // forgotten. Times are whole minutes, so a claim in the review's own minute may
            // predate it and counts as unanswered.
            let newest = leads().map(|(_, at)| at).max();
            let behind: Vec<&str> = leads()
                .filter(|(_, at)| Some(*at) == newest && **at <= posted)
                .map(|((_, worker), _)| worker.as_str())
                .collect();
            if newest.is_none() || !behind.is_empty() {
                // Both name the reviewed commit rather than the PR head. Otherwise a late
                // review of a superseded commit would spend the one message the head's own
                // review is owed. With no commit from GitHub, the posted time stands in.
                let (on, key, place) = if oid.is_empty() {
                    ("?", format!("?{clock}"), "an unknown commit".to_owned())
                } else {
                    (
                        sha7(oid),
                        sha7(oid).to_owned(),
                        format!("commit {}", sha7(oid)),
                    )
                };
                let who = if behind.is_empty() {
                    "no owner".to_owned()
                } else {
                    format!("waits on {}", behind.join(","))
                };
                tag = format!(" | REVIEW UNSEEN (posted {clock} on {on}, {who})");
                for worker in behind {
                    notices.push([
                        worker.to_owned(),
                        format!("{worker} #{number} {key}"),
                        format!("#{number}: CI posted its review of {place} at {clock} ({review}). Read it and work through its findings. This message comes once per reviewed commit."),
                    ]);
                }
            }
        }

        let merge = self.merge(head);
        let row = format!(
            "#{number}  {} | {} | {ci} | {review} | {ready} | merge {merge} | owner {}{tag}",
            sha7(head),
            pr["headRefName"].as_str().unwrap_or_default(),
            self.statuses.owner(&format!(r"#{number}\b")),
        );
        // `importants` is read from the head's own `claude-review` status, so a verdict CI carried
        // over to a trunk-merge or rebase head counts; a pending or failed status has no count,
        // and a head with no review round yet or a draft is left unreported.
        let needs =
            (report.newest.is_some() && pr["isDraft"] != true && report.importants > Some(0))
                .then(|| failing.join(","));
        let mut found = actions(head, &word, &report.red, report.threads, &merge);
        found.extend(needs.map(|fails| ("needs", format!("{}: {fails}", sha7(head)))));
        (row, word, notices, found)
    }

    /// The files `rev` changed since it left the trunk, less those the trunk now holds the
    /// same, so a branch left behind by its squash merge claims none of them.
    fn committed(&self, rev: &str) -> Option<BTreeSet<String>> {
        let names = |range: &[&str]| -> Option<BTreeSet<String>> {
            let diff: &[&str] = &["diff", "--name-only", "--no-renames", "-z"];
            let listing = self.pinned.read(&[diff, range].concat())?;
            Some(paths(&listing).map(str::to_owned).collect())
        };
        let changed = names(&[&format!("{}...{rev}", self.trunk)])?;
        Some(&changed & &names(&[&self.trunk, rev])?)
    }

    /// One row per worktree whose branch has no PR in `prs`, a list of `(branch, number)`.
    /// Every worktree's files go into `overlap`, under its PR's number when it has one.
    fn worktree_rows(
        &self,
        common: &str,
        prs: &[(&str, u64)],
        overlap: &mut Overlap,
    ) -> Vec<String> {
        let listed = git(".", &["worktree", "list", "--porcelain"]).unwrap_or_default();
        let mut rows = Vec::new();
        for block in listed.split("\n\n") {
            let field = |key: &str| {
                block
                    .lines()
                    .find_map(|line| line.strip_prefix(key))
                    .unwrap_or_default()
            };
            let (path, head, branch) = (
                field("worktree "),
                field("HEAD "),
                field("branch refs/heads/"),
            );
            let Some((_, name)) = path.rsplit_once("/.worktrees/") else {
                continue;
            };
            let pr = prs.iter().find(|(of, _)| *of == branch);
            let unit = pr.map_or_else(
                || Unit::Worktree(name.to_owned()),
                |(_, number)| Unit::Pr(*number),
            );
            // A head this leaves missing shows as unknown or failed below.
            self.pinned.fetch_local(head);
            let dirty = uncommitted(common, path);
            overlap.add(&unit, self.committed(head));
            overlap.add(&unit, dirty.clone());
            if pr.is_some() {
                continue;
            }
            let range = format!("{}..{head}", self.trunk);
            let ahead = self.pinned.read(&["rev-list", "--count", &range]);
            let dirty = dirty.map(|files| files.len().to_string());
            let names: Vec<String> = [name, branch]
                .iter()
                .filter(|name| !name.is_empty())
                .map(|name| regex_lite::escape(name))
                .collect();
            rows.push(format!(
                "wt:{name}  {} | {} | no PR, {} commits ahead, {} files uncommitted | merge {} | owner {}",
                sha7(head),
                if branch.is_empty() {
                    "(detached)"
                } else {
                    branch
                },
                ahead.as_deref().unwrap_or("?"),
                dirty.as_deref().unwrap_or("?"),
                self.merge(head),
                // Bounded on both sides, so issue-1 does not claim a line about issue-12.
                self.statuses
                    .owner(&format!(r"(?:^|[^\w-])(?:{})(?:$|[^\w-])", names.join("|"))),
            ));
        }
        rows
    }
}

/// A sink for `changed` that appends to the lead's inbox: the lines are in the inbox when
/// `flush` returns, so `changed` moves its record only after they are durable.
struct InboxWriter<'a>(&'a Path, Vec<u8>);

impl Write for InboxWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.1.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.1.is_empty() {
            crate::common::append_inbox(self.0, &String::from_utf8_lossy(&self.1))?;
            self.1.clear();
        }
        Ok(())
    }
}

/// Whether a worker worktree exists, which is when a dead watch costs the lead a wake-up.
fn has_workers(main: &Path) -> bool {
    std::fs::read_dir(main.join(".worktrees")).is_ok_and(|mut dir| dir.next().is_some())
}

/// Put one `WATCH down` line in the inbox per outage: a marker file is set with the line and
/// cleared when a fresh beat is seen. In the inbox, the line reaches a lead tailing it, one
/// running `board --inbox`, and the mod that delivers the inbox alike. The marker lives in
/// `logs/`, which the launcher creates and denies a worker, so a worker cannot plant one.
fn watch_notice(main: &Path, work: &Path) {
    let marker = work.join("logs/watch-down");
    if !crate::watch::down(main, work) {
        let _ = std::fs::remove_file(&marker);
        return;
    }
    if marker.exists() || !has_workers(main) {
        return;
    }
    let line = "WATCH down: run claude-hooks workers to restart its window\n";
    let _ = std::fs::create_dir_all(work.join("logs"));
    if crate::common::append_inbox(work, line).is_ok() {
        let _ = crate::common::write_nofollow(&marker, b"1\n");
    }
}

/// Whether to show the inbox line: any but a `GRANT?` one whose request has closed (granted,
/// withdrawn or past its window) or that already stands in this batch.
fn still_open<'a>(line: &'a str, requests: &Path, listed: &mut HashSet<&'a str>) -> bool {
    let id = line
        .strip_prefix("GRANT? ")
        .and_then(|rest| rest.split(' ').nth(1))
        .filter(|id| id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()));
    id.is_none_or(|id| listed.insert(id) && fresh(&requests.join(format!("{id}.json"))))
}

/// Print each whole inbox line past the offset `lead-inbox.read` holds, then move that offset
/// past them.
fn inbox(main: &Path, work: &Path) -> Result<(), String> {
    watch_notice(main, work);
    let path = work.join("lead-inbox.txt");
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let mark = work.join("lead-inbox.read");
    // An offset that no longer ends a line means the file was cut or replaced: start over.
    let read = std::fs::read_to_string(&mark)
        .ok()
        .and_then(|read| read.trim().parse::<usize>().ok())
        .filter(|read| text.get(..*read).is_some_and(|seen| seen.ends_with(b"\n")))
        .unwrap_or(0);
    // A line still being written waits for its newline.
    let Some(last) = text[read..].iter().rposition(|byte| *byte == b'\n') else {
        return Ok(());
    };
    let end = read + last + 1;
    let batch = String::from_utf8_lossy(&text[read..end]);
    let (requests, mut listed) = (work.join("requests"), HashSet::new());
    let shown: String = batch
        .lines()
        .filter(|line| still_open(line, &requests, &mut listed))
        .map(|line| clean(line) + "\n")
        .collect();
    // Printed before the offset moves: showing a request twice beats losing it.
    let mut out = std::io::stdout();
    out.write_all(shown.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|error| format!("stdout: {error}"))?;
    std::fs::write(&mark, format!("{end}\n"))
        .map_err(|error| format!("{}: {error}", mark.display()))
}

/// One thing on a PR that needs the lead: a kind and a detail that changes with the thing.
type Action = (&'static str, String);

/// What on a PR needs the lead, as counts and a head: never a CI check name or a path, which a
/// worker wrote and which would reach the lead's wake-up lines. (A `needs` line, added by
/// the caller, holds only ready-check's fixed row names.) `threads` is `(unresolved, all)`:
/// the line is keyed on the total, so a thread that opens beside another still prints once.
fn actions(
    head: &str,
    word: &str,
    red: &[String],
    threads: (usize, u64),
    merge: &str,
) -> Vec<Action> {
    let mut found = Vec::new();
    // The head is in the line, so a new head that is ready or red again is new.
    let head = sha7(head);
    if word == "ready" {
        found.push(("ready", head.to_owned()));
    }
    if word == "CI failed" {
        found.push(("red", format!("{head} failed: {}", red.len())));
    }
    if threads.0 > 0 {
        found.push(("threads", format!("open, {} in all", threads.1)));
    }
    if let Some(paths) = merge.strip_prefix("conflicts: ") {
        found.push(("conflict", format!("paths: {}", paths.split(' ').count())));
    }
    found
}

/// One line for each action that is new since the last run, and keep what is current in
/// `board-seen.txt`: an action that clears and returns shows again. The lines are written and
/// flushed before the record moves, as `inbox` does: showing an action twice beats losing it.
fn changed(work: &Path, prs: &[(u64, Vec<Action>)], out: &mut impl Write) -> Result<(), String> {
    let path = work.join("board-seen.txt");
    let seen = crate::common::read_nofollow(&path).unwrap_or_default();
    let mut current = String::new();
    let mut shown = String::new();
    for (number, found) in prs {
        for (kind, detail) in found {
            let line = clean(&format!("#{number} {kind} {detail}"))
                .trim_end()
                .to_owned()
                + "\n";
            // The record holds a needs line up to its colon: the head is once, whichever
            // checks fail on later runs.
            let key = match (*kind, line.split_once(':')) {
                ("needs", Some((key, _))) => key,
                _ => line.trim_end(),
            };
            if !seen.lines().any(|old| old == key) {
                shown += &line;
            }
            current += key;
            current += "\n";
        }
    }
    out.write_all(shown.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|error| format!("stdout: {error}"))?;
    crate::common::write_nofollow(&path, current.as_bytes())
        .map_err(|error| format!("{}: {error}", path.display()))
}

pub fn run(args: &[String]) {
    let fail = |message: String| -> ! {
        eprintln!("board: {message}");
        exit(2)
    };
    let (sent_file, inbox_only, changes, to_inbox) = match args {
        [] => (None, false, false, false),
        [flag, file] if flag == "--notify" => (Some(file), false, false, false),
        [flag] if flag == "--inbox" => (None, true, false, false),
        [flag] if flag == "--changes" => (None, false, true, false),
        [flag, append] if flag == "--changes" && append == "--append" => (None, false, true, true),
        _ => {
            eprintln!(
                "usage: claude-hooks board [--notify <sent-file> | --inbox | --changes [--append]]"
            );
            exit(2)
        }
    };
    // A worker writes its worktree, `.git` file included: git run there as the lead would
    // read a config the worker planted, and run its helpers.
    let cwd = std::env::current_dir().unwrap_or_default();
    if cwd
        .components()
        .any(|part| part.as_os_str() == ".worktrees")
    {
        fail("run it from the main checkout, not inside .worktrees/".to_owned());
    }
    let common = pinned::common_dir(".").unwrap_or_else(|reason| fail(reason));
    let main = Path::new(&common).parent().unwrap_or(Path::new("/"));
    let work = || {
        agent_work(main).unwrap_or_else(|| fail("no state directory: set AGENT_WORK".to_owned()))
    };
    if inbox_only {
        return inbox(main, &work()).unwrap_or_else(|error| fail(error));
    }
    // `--changes` and `--notify` record what they saw, so only the plain table goes on past a
    // profile it cannot read.
    let mut unread = false;
    let profile = Config::read(main).unwrap_or_else(|reason| {
        if changes || sent_file.is_some() {
            Config::refuse(&reason)
        }
        unread = true;
        eprintln!("board: {reason} GIT_TRUNK comes from the environment, else it is main.");
        Config::parse("")
    });
    let trunk = Some(profile.get("GIT_TRUNK"))
        .filter(|trunk| !trunk.is_empty())
        .unwrap_or_else(|| "main".into());
    let work = work();
    let pinned = Pinned::new(Path::new(&common), &work)
        .unwrap_or_else(|| fail("could not set up the lead's store".to_owned()));
    let trunk_id = pinned
        .origin_tip(&trunk)
        .and_then(|tip| tip.ok_or_else(|| format!("origin has no {trunk} branch")))
        .unwrap_or_else(|reason| fail(format!("fetch origin {trunk} failed: {reason}")));

    let prs = gh_json(&[
        "pr", "list", "--state", "open", "--limit", "100", "--json", PR_FIELDS,
    ])
    .unwrap_or_else(|error| fail(error));
    let prs = prs.as_array().map_or(&[][..], Vec::as_slice);
    for head in prs.iter().filter_map(|pr| pr["headRefOid"].as_str()) {
        // A head this leaves missing shows as "merge failed" on its row.
        pinned.obtain(head);
    }

    let board = Board {
        pinned,
        trunk: trunk_id,
        statuses: Statuses::read(&work.join("handoffs")),
        waived: waived_branches(),
        small_skip: OnceLock::new(),
        dislike_logins: OnceLock::new(),
    };

    // A row waits on a gh read above all, so each batch of PRs is read at once.
    let pr_rows: Vec<_> = prs
        .chunks(PARALLEL)
        .flat_map(|chunk| {
            std::thread::scope(|scope| {
                let running: Vec<_> = chunk
                    .iter()
                    .map(|pr| scope.spawn(|| board.pr_row(pr)))
                    .collect();
                running
                    .into_iter()
                    .map(|row| row.join().expect("a PR row"))
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    if changes {
        let found: Vec<_> = prs
            .iter()
            .zip(pr_rows)
            .map(|(pr, (_, _, _, found))| (pr["number"].as_u64().unwrap_or_default(), found))
            .collect();
        let done = if to_inbox {
            changed(&work, &found, &mut InboxWriter(&work, Vec::new()))
        } else {
            changed(&work, &found, &mut std::io::stdout())
        };
        return done.unwrap_or_else(|error| fail(error));
    }
    let prefix = Some(profile.get("WORKTREE_BRANCH_PREFIX"))
        .filter(|prefix| !prefix.is_empty())
        .unwrap_or_else(|| "feature".into());
    let words = prs
        .iter()
        .zip(&pr_rows)
        .map(|(pr, (_, word, _, _))| (pr, word.as_str()));
    // The board is whole without it: only the tree shows what it holds.
    // A guessed prefix would save a wrong tree.
    let saved = if unread {
        Ok(())
    } else {
        worker_tree::save(&work, &prefix, words)
    };
    if let Err(error) = saved {
        eprintln!("board: the window tree keeps its older PR states: {error}");
    }
    let mut overlap = Overlap::default();
    let mut pr_branches = Vec::new();
    for pr in prs {
        let number = pr["number"].as_u64().unwrap_or_default();
        let head = pr["headRefOid"].as_str().unwrap_or_default();
        overlap.add(&Unit::Pr(number), board.committed(head));
        if let Some(branch) = pr["headRefName"].as_str() {
            pr_branches.push((branch, number));
        }
    }

    println!("INFO trunk: origin/{trunk} {}", sha7(&board.trunk));
    // On the screen only: the lines `--notify` prints go to workers as they are.
    if sent_file.is_none()
        && (!prs.is_empty() || has_workers(main))
        && crate::watch::down(main, &work)
    {
        println!("WATCH down: run claude-hooks workers to restart its window");
    }
    for (row, _, _, _) in &pr_rows {
        println!("{}", clean(row));
    }
    for row in board.worktree_rows(&common, &pr_branches, &mut overlap) {
        println!("{}", clean(&row));
    }
    for row in overlap.rows() {
        println!("{}", clean(&row));
    }
    // What only the user can do, in a file of the lead's that no worker writes.
    let actions = std::fs::read_to_string(work.join("user-actions.md")).unwrap_or_default();
    for action in actions.lines().filter_map(|line| line.strip_prefix("- ")) {
        println!("{}", clean(&format!("user: {action}")));
    }

    let Some(sent_file) = sent_file else {
        return;
    };
    let mut sent: HashSet<String> = std::fs::read_to_string(sent_file)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    let mut record = std::fs::File::options()
        .append(true)
        .create(true)
        .open(sent_file)
        .unwrap_or_else(|error| fail(format!("{sent_file}: {error}")));
    for [worker, key, message] in pr_rows.into_iter().flat_map(|(_, _, notices, _)| notices) {
        if !sent.insert(key.clone()) {
            continue;
        }
        // The key is on disk before the line is out: if the caller dies or its send fails,
        // the worker goes without this message rather than getting it twice.
        if let Err(error) = writeln!(record, "{key}") {
            fail(format!("{sent_file}: {error}"))
        }
        println!("{worker}\t{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::{actions, changed};
    use std::path::{Path, PathBuf};

    #[test]
    fn a_quiet_pr_has_no_action() {
        assert!(actions("abcdef0123", "CI pending", &[], (0, 2), "clean").is_empty());
    }

    #[test]
    fn reads_ready_red_threads_and_conflicts() {
        let red = ["build=FAILURE".to_owned()];
        assert_eq!(
            actions("abcdef0123", "CI failed", &red, (1, 3), "conflicts: a b"),
            [
                ("red", "abcdef0 failed: 1".to_owned()),
                ("threads", "open, 3 in all".to_owned()),
                ("conflict", "paths: 2".to_owned())
            ]
        );
        let ready = actions("abcdef0123", "ready", &[], (0, 0), "clean");
        assert_eq!(ready, [("ready", "abcdef0".to_owned())]);
    }

    #[test]
    fn needs_prints_once_per_head_and_again_on_a_new_one() {
        let work = state("needs");
        let on = |head: &str, fails: &str| {
            let found = vec![("needs", format!("{head}: {fails}"))];
            lines(&work, &[(7, found)]).unwrap()
        };
        assert_eq!(
            on("abcdef0", "importants,checks"),
            "#7 needs abcdef0: importants,checks\n"
        );
        // The same head with other checks failing is not new.
        assert_eq!(on("abcdef0", "importants"), "");
        assert_eq!(on("abcdef0", "importants,threads"), "");
        assert_eq!(
            on("1234567", "importants"),
            "#7 needs 1234567: importants\n"
        );
    }

    fn state(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("board-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn lines(work: &Path, prs: &[(u64, Vec<(&'static str, String)>)]) -> Result<String, String> {
        let mut out = Vec::new();
        changed(work, prs, &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    fn red(count: usize) -> Vec<(u64, Vec<(&'static str, String)>)> {
        let checks = vec!["a=FAILURE".to_owned(); count];
        vec![(
            7,
            actions("abcdef0123", "CI failed", &checks, (0, 0), "clean"),
        )]
    }

    #[test]
    fn prints_an_action_once_and_again_after_it_clears() {
        let work = state("once");
        let seen = work.join("board-seen.txt");
        let shown = |prs: Vec<_>| lines(&work, &prs).unwrap();
        let one = "#7 red abcdef0 failed: 1\n";
        assert_eq!(shown(red(1)), one);
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), one);
        // Unchanged: nothing new, and the record stands.
        assert_eq!(shown(red(1)), "");
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), one);
        // Another check going red is new.
        assert_eq!(shown(red(2)), "#7 red abcdef0 failed: 2\n");
        // Cleared: the record empties, so a return shows again.
        assert_eq!(shown(vec![]), "");
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), "");
        assert_eq!(shown(red(1)), one);
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn the_same_red_on_a_new_head_is_new() {
        let work = state("head");
        let on = |head: &str| {
            vec![(
                7,
                actions(
                    head,
                    "CI failed",
                    &["a=FAILURE".to_owned()],
                    (0, 0),
                    "clean",
                ),
            )]
        };
        assert_eq!(
            lines(&work, &on("abcdef0123")).unwrap(),
            "#7 red abcdef0 failed: 1\n"
        );
        assert_eq!(
            lines(&work, &on("1234567abc")).unwrap(),
            "#7 red 1234567 failed: 1\n"
        );
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn follows_no_link_planted_at_the_record() {
        let work = state("link");
        let target = work.join("elsewhere");
        std::fs::write(&target, "keep\n").unwrap();
        std::os::unix::fs::symlink(&target, work.join("board-seen.txt")).unwrap();
        assert!(lines(&work, &red(1)).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep\n");
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn records_an_action_only_once_its_line_is_out() {
        let work = state("closed");
        // A file open for reading takes no write: the reader of the pipe has gone.
        let mut closed = std::fs::File::open("/dev/null").unwrap();
        assert!(changed(&work, &red(1), &mut closed).is_err());
        assert!(!work.join("board-seen.txt").exists());
        assert_eq!(lines(&work, &red(1)).unwrap(), "#7 red abcdef0 failed: 1\n");
        let _ = std::fs::remove_dir_all(&work);
    }
}
