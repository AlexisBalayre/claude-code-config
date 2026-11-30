use crate::common::{agent_work, git, Config};
use crate::ready_check::{clean, evaluate, gh_json, head_state, sha7, waived_branches, PR_FIELDS};
use regex_lite::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::{Display, Formatter};
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::{exit, Command, Stdio};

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
            Regex::new(r"^\d{4}-\d{2}-\d{2}-([a-z][a-z0-9]*-\d+)\.md$").expect("a pattern");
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

/// Merge `rev` into the trunk in memory: "clean", "conflicts: <paths>" or "failed".
fn merge(trunk: &str, rev: &str) -> String {
    let out = Command::new("git")
        .args(["merge-tree", "--write-tree", "--name-only", trunk, rev])
        .stderr(Stdio::null())
        .output();
    let Ok(out) = out else {
        return "failed".to_owned();
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut lines = stdout.lines();
    // Exit 1 means a conflict only when the first line is the merged tree's id: git also
    // exits 1, with no id, on a rev it cannot merge.
    let has_tree = lines
        .next()
        .is_some_and(|tree| tree.len() >= 40 && tree.bytes().all(|b| b.is_ascii_hexdigit()));
    match out.status.code() {
        Some(0) => "clean".to_owned(),
        Some(1) if has_tree => {
            let paths: Vec<&str> = lines.take_while(|line| !line.is_empty()).collect();
            format!("conflicts: {}", paths.join(" "))
        }
        _ => "failed".to_owned(),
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
    let link = format!("{worktree}/.git");
    let mut admin_dirs = std::fs::read_dir(format!("{common}/worktrees"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|dir| {
            std::fs::read_to_string(dir.join("gitdir")).is_ok_and(|named| named.trim_end() == link)
        });
    // Two admin dirs naming one worktree means one was planted.
    let (admin_dir, None) = (admin_dirs.next()?, admin_dirs.next()) else {
        return None;
    };
    // A gitlink's nested repository is the worker's too, and --ignore-submodules=dirty keeps
    // status out of it whatever the worktree's .gitmodules asks.
    // A relative core.fsmonitor in the lead's config would run a script of the worker's tree.
    // Empty, since before git 2.36 "false" names a hook command. Without renames each entry
    // holds one path, and every untracked file is listed rather than its directory. A status
    // that takes its optional index lock makes the worker's own add or commit fail meanwhile.
    let out = Command::new("git")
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
    /// The trunk's commit id as fetched, so a ref moved during the run changes no row.
    trunk: String,
    statuses: Statuses,
    waived: Vec<String>,
}

impl Board {
    fn pr_row(&self, pr: &Value) -> (String, Vec<Notice>) {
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
        let report = evaluate(pr, state.as_ref().unwrap_or(&Value::Null), &self.waived);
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
        let stale = report.newest.as_ref().is_some_and(|(_, oid)| oid != head);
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

        let row = format!(
            "#{number}  {} | {} | {ci} | {review} | {ready} | merge {} | owner {}{tag}",
            sha7(head),
            pr["headRefName"].as_str().unwrap_or_default(),
            merge(&self.trunk, head),
            self.statuses.owner(&format!(r"#{number}\b")),
        );
        (row, notices)
    }

    /// The files `rev` changed since it left the trunk, less those the trunk now holds the
    /// same, so a branch left behind by its squash merge claims none of them.
    fn committed(&self, rev: &str) -> Option<BTreeSet<String>> {
        let names = |range: &[&str]| -> Option<BTreeSet<String>> {
            let diff: &[&str] = &["diff", "--name-only", "--no-renames", "-z"];
            let listing = git(".", &[diff, range].concat())?;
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
            let dirty = uncommitted(common, path);
            overlap.add(&unit, self.committed(head));
            overlap.add(&unit, dirty.clone());
            if pr.is_some() {
                continue;
            }
            let ahead = git(
                ".",
                &["rev-list", "--count", &format!("{}..{head}", self.trunk)],
            );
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
                merge(&self.trunk, head),
                // Bounded on both sides, so issue-1 does not claim a line about issue-12.
                self.statuses
                    .owner(&format!(r"(?:^|[^\w-])(?:{})(?:$|[^\w-])", names.join("|"))),
            ));
        }
        rows
    }
}

/// Print each whole inbox line past the offset `lead-inbox.read` holds, then move that offset
/// past them.
fn inbox(work: &Path) -> Result<(), String> {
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
    let shown: String = String::from_utf8_lossy(&text[read..end])
        .lines()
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

pub fn run(args: &[String]) {
    let fail = |message: String| -> ! {
        eprintln!("board: {message}");
        exit(2)
    };
    let (sent_file, inbox_only) = match args {
        [] => (None, false),
        [flag, file] if flag == "--notify" => (Some(file), false),
        [flag] if flag == "--inbox" => (None, true),
        _ => {
            eprintln!("usage: claude-hooks board [--notify <sent-file> | --inbox]");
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
    let common = git(
        ".",
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .unwrap_or_else(|| fail("run it inside the repository".to_owned()));
    let main = Path::new(&common).parent().unwrap_or(Path::new("/"));
    let work = || {
        agent_work(main).unwrap_or_else(|| fail("no state directory: set AGENT_WORK".to_owned()))
    };
    if inbox_only {
        return inbox(&work()).unwrap_or_else(|error| fail(error));
    }
    let trunk = Some(Config::load(main).get("GIT_TRUNK"))
        .filter(|trunk| !trunk.is_empty())
        .unwrap_or_else(|| "main".into());
    // By its full name: a bare origin/<trunk> resolves to a branch or tag of that name first.
    let trunk_ref = format!("refs/remotes/origin/{trunk}");
    let fetched = git(
        ".",
        &[
            "fetch",
            "--quiet",
            "origin",
            &format!("+refs/heads/{trunk}:{trunk_ref}"),
        ],
    )
    .and_then(|_| git(".", &["rev-parse", &format!("{trunk_ref}^{{commit}}")]));
    let trunk_id = fetched.unwrap_or_else(|| fail(format!("fetch origin {trunk} failed")));

    let prs = gh_json(&[
        "pr", "list", "--state", "open", "--limit", "100", "--json", PR_FIELDS,
    ])
    .unwrap_or_else(|error| fail(error));
    let prs = prs.as_array().map_or(&[][..], Vec::as_slice);
    let missing: Vec<&str> = prs
        .iter()
        .filter_map(|pr| pr["headRefOid"].as_str())
        .filter(|oid| git(".", &["cat-file", "-e", &format!("{oid}^{{commit}}")]).is_none())
        .collect();
    if !missing.is_empty() {
        // A head this leaves missing shows as "merge failed" on its row.
        let _ = git(
            ".",
            &[&["fetch", "--quiet", "origin"], missing.as_slice()].concat(),
        );
    }

    let board = Board {
        trunk: trunk_id,
        statuses: Statuses::read(&work().join("handoffs")),
        waived: waived_branches(),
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
    for (row, _) in &pr_rows {
        println!("{}", clean(row));
    }
    for row in board.worktree_rows(&common, &pr_branches, &mut overlap) {
        println!("{}", clean(&row));
    }
    for row in overlap.rows() {
        println!("{}", clean(&row));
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
    for [worker, key, message] in pr_rows.into_iter().flat_map(|(_, notices)| notices) {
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
