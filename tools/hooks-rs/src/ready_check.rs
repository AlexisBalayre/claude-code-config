use crate::common::{git, Config};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{Error, ErrorKind};
use std::process::{exit, Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub(crate) const PR_FIELDS: &str =
    "number,state,isDraft,headRefName,headRefOid,mergeStateStatus,reviews,title,body,isCrossRepository";

// gh's statusCheckRollup drops a status's description, where the poster's count of importants
// lives, and the event a run came from, so the checks are read here, by the head's id rather
// than by the PR's current head: a push between the two reads must not pair one head's checks
// with another's verdict.
const HEAD_STATE: &str = "query($owner:String!,$name:String!,$n:Int!,$oid:GitObjectID!){\
repository(owner:$owner,name:$name){\
pullRequest(number:$n){reviewThreads(first:100){totalCount nodes{isResolved \
comments(first:1){nodes{body author{__typename login} editor{login} \
reactions(content:THUMBS_DOWN,first:100){nodes{user{login}}}}}}} \
comments(last:100){nodes{body authorAssociation author{__typename login} editor{login}}} \
opening:comments(first:100){nodes{body author{__typename login} editor{login}}}}\
object(oid:$oid){... on Commit{status{context(name:\"claude-review\"){state description targetUrl}}\
statusCheckRollup{contexts(first:100){totalCount nodes{__typename \
... on CheckRun{name status conclusion startedAt completedAt \
checkSuite{workflowRun{event workflow{name}}}} ... on StatusContext{context state}}}}}}}}";

/// The body as GitHub shows it, less its hidden comments: CommonMark's HTML block type 2. A
/// comment is hidden only when `<!--` opens a line (an indent of up to 3 spaces first) outside a
/// fenced block; it runs to the first line holding `-->`, or to the end of the body when none
/// does. A `<!--` anywhere else is text. A fence opens on a run of 3 or more backticks or
/// tildes (indent up to 3) and closes on a run of the same character at least as long, with
/// nothing after it.
pub(crate) fn visible_body(body: &str) -> String {
    let mut out = String::new();
    let (mut fence, mut hidden): (Option<(char, usize)>, bool) = (None, false);
    for line in body.split_inclusive('\n') {
        if hidden {
            hidden = !line.contains("-->");
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        let rest = line[indent..].trim_end_matches(['\n', '\r']);
        let run = |mark: char| rest.chars().take_while(|&c| c == mark).count();
        if indent <= 3 {
            if let Some((mark, open)) = fence {
                let closing = run(mark);
                if closing >= open && rest[closing..].trim().is_empty() {
                    fence = None;
                }
            } else if let Some(mark) = ['`', '~'].into_iter().find(|&mark| run(mark) >= 3) {
                fence = Some((mark, run(mark)));
            } else if rest.starts_with("<!--") {
                hidden = !line.contains("-->");
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

/// What is wrong with a PR body's layout, empty when it is right. The rule is written here and
/// in the `pr-description` template: the four headings; after `## Merge danger`, one of `Closes #N`,
/// `Part of #N`, `Refs #N` or `No issue` alone on its line with no period (with
/// `TRACKER_ID_PATTERN` recorded, an id it matches may replace `#N`); a
/// `Proof: <test|check|removal>: <evidence>` line after a blank line, as the last line of the
/// body; no `Generated with` footer.
pub(crate) fn body_layout(body: &str) -> Vec<String> {
    // A comment does not render, so it is no part of the layout: the template's own trailing
    // comment must not count as text after the Proof line.
    let visible = visible_body(body);
    let body = visible.as_str();
    let mut wrong: Vec<String> = ["## Goal", "## What changed", "## Done", "## Merge danger"]
        .iter()
        .filter(|heading| !body.lines().any(|line| line.trim_end() == **heading))
        .map(|heading| format!("no {heading} heading"))
        .collect();
    let lines: Vec<&str> = body.lines().collect();
    // Directly under a ticked item the line would read as that item's evidence, so it counts
    // only at the top or after a blank line.
    let proofs: Vec<usize> = (0..lines.len())
        .filter(|&at| {
            (at == 0 || lines[at - 1].trim().is_empty())
                && ["test", "check", "removal"].iter().any(|form| {
                    lines[at]
                        .strip_prefix(&format!("Proof: {form}: "))
                        .is_some_and(|evidence| !evidence.trim().is_empty())
                })
        })
        .collect();
    if proofs.is_empty() {
        wrong.push(
            "no \"Proof: <test|check|removal>: <evidence>\" line after a blank line".to_owned(),
        );
    }
    let danger = lines
        .iter()
        .position(|line| line.trim_end() == "## Merge danger");
    let after = danger.map_or(&[][..], |danger| &lines[danger + 1..]);
    let github = |line: &&str| {
        let line = line.trim_end();
        line == "No issue"
            || ["Closes #", "Part of #", "Refs #"].iter().any(|word| {
                line.strip_prefix(word)
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
    };
    if danger.is_some() && !after.iter().any(github) {
        // Read only now, and from the main checkout: a worktree's copy is its branch's own.
        let (tracked, note) = match Config::read_main(crate::common::project_dir())
            .and_then(|config| config.id_pattern())
        {
            Ok(None) => (false, String::new()),
            Ok(Some(id)) => (
                after.iter().any(|line| {
                    ["Closes ", "Part of ", "Refs "].iter().any(|word| {
                        line.trim_end()
                            .strip_prefix(word)
                            .is_some_and(|ticket| id.is_match(ticket))
                    })
                }),
                " (an id that matches TRACKER_ID_PATTERN may replace #N)".to_owned(),
            ),
            Err(error) => (false, format!(" ({error})")),
        };
        if !tracked {
            wrong.push(format!(
                "no \"Closes #N\", \"Part of #N\", \"Refs #N\" or \"No issue\" line of its own, with no period, after the Merge danger heading{note}"
            ));
        }
    }
    // The footer opens a line, after an emoji at most: the words inside a sentence are prose,
    // and the footer's last line is often a session link, so the last line is no test.
    let footer = lines.iter().position(|line| {
        line.trim_start_matches(|c: char| c.is_whitespace() || !c.is_ascii())
            .starts_with("Generated with")
    });
    if footer.is_some() {
        wrong.push("a \"Generated with\" footer".to_owned());
    }
    // The Proof line closes the body, and so follows the closing line: nothing but a footer
    // comes after it.
    let end = footer.unwrap_or(lines.len());
    let last = (0..end).rev().find(|&at| !lines[at].trim().is_empty());
    if !proofs.is_empty() && !last.is_some_and(|last| proofs.contains(&last)) {
        wrong.push("the Proof line is not the last line of the body".to_owned());
    }
    wrong
}

/// One entry for each em or en dash in the named texts, as `2 U+2014 in the body`.
fn dash_hits(texts: &[(&str, &str)]) -> Vec<String> {
    let mut dashes = Vec::new();
    for (place, text) in texts {
        for dash in ['\u{2014}', '\u{2013}'] {
            let count = text.matches(dash).count();
            if count > 0 {
                dashes.push(format!("{count} U+{:04X} in the {place}", dash as u32));
            }
        }
    }
    dashes
}

const USAGE: &str = "usage: claude-hooks ready-check <pr> | --body-file <file> [--branch <b>]";

/// `ready-check --body-file <file> [--branch <b>]`: a draft body's checks, and with a branch its
/// production lines against the cap `added-lines` applies in CI, which stays the one source of
/// the cap: a fail at the cap, or from 400 with no `Size: <why it cannot split>` line.
fn check_draft(file: &str, branch: Option<&str>) -> ! {
    let body = crate::common::read_nofollow(std::path::Path::new(file)).unwrap_or_else(|| {
        eprintln!("ready-check: {file}: cannot read it, or it is a link");
        exit(2)
    });
    let mut rows: Vec<(&str, &str, String)> = Vec::new();
    let wrong = body_layout(&body);
    let detail = if wrong.is_empty() {
        "the four headings, the closing line and the Proof line are there, with no \"Generated with\" footer".to_owned()
    } else {
        wrong.join(", ")
    };
    rows.push((level(wrong.is_empty()), "body", detail));
    let dashes = dash_hits(&[("body", &body)]);
    let detail = if dashes.is_empty() {
        "no U+2014 or U+2013 in the body".to_owned()
    } else {
        dashes.join(", ")
    };
    rows.push((level(dashes.is_empty()), "dashes", detail));
    if let Some(branch) = branch {
        let trunk =
            Some(crate::common::Config::load(crate::common::project_dir()).get("GIT_TRUNK"))
                .filter(|trunk| !trunk.is_empty())
                .unwrap_or_else(|| "main".into());
        let upstream = format!("origin/{trunk}");
        // The full ref, as pre-push has it: a local branch named `origin/<trunk>` would win
        // over the remote-tracking ref on the short name.
        let trunk_ref = format!("refs/remotes/{upstream}");
        let base = git(".", &["merge-base", &trunk_ref, branch]).unwrap_or_else(|| {
            eprintln!("ready-check: no merge base of {upstream} and {branch}");
            exit(2)
        });
        let count = crate::added_lines::count(&base, branch).unwrap_or_else(|code| exit(code));
        let noted = visible_body(&body).lines().any(|line| {
            line.strip_prefix("Size:")
                .is_some_and(|why| !why.trim().is_empty())
        });
        // The user's waiver of a branch lifts the cap here as it does for the push and the PR.
        let waived = waived_branches().iter().any(|waived| waived == branch);
        let (verdict, advice) = match (count.level, noted) {
            ("fail", _) if waived => ("WARN", "over the cap, waived by the user"),
            ("fail", _) => ("FAIL", "over the cap, split the PR"),
            ("warn", false) => (
                "FAIL",
                "from 400 the body needs a \"Size: <why it cannot split>\" line",
            ),
            ("warn", true) => ("PASS", "over 400, with the Size line"),
            _ => ("PASS", "under 400"),
        };
        rows.push((
            verdict,
            "size",
            format!(
                "{} production lines over {upstream}, fails at {}: {advice}",
                count.added, count.fail_at
            ),
        ));
    }
    for (level, check, detail) in &rows {
        println!("{}", clean(&format!("{level} {check}: {detail}")));
    }
    let failed = rows.iter().any(|(level, _, _)| *level == "FAIL");
    println!("VERDICT: {}", level(!failed));
    exit(i32::from(failed))
}

/// Run a gh read and parse the JSON it prints; Err holds one line for stderr.
pub(crate) fn gh_json(args: &[&str]) -> Result<Value, String> {
    let out = Command::new("gh").args(args).output();
    parsed(args, out)
}

/// As `gh_json`, killing a `gh` that has not exited within `limit`.
pub(crate) fn gh_json_within(args: &[&str], limit: Duration) -> Result<Value, String> {
    let out = Command::new("gh")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            let end = Instant::now() + limit;
            while child.try_wait()?.is_none() {
                if Instant::now() >= end {
                    let _ = child.kill();
                    let _ = child.wait();
                    let late = format!("no answer in {}s", limit.as_secs());
                    return Err(Error::new(ErrorKind::TimedOut, late));
                }
                sleep(Duration::from_millis(50));
            }
            child.wait_with_output()
        });
    parsed(args, out)
}

pub(crate) fn parsed(args: &[&str], out: std::io::Result<Output>) -> Result<Value, String> {
    let call = format!("gh {} {}", args[0], args[1]);
    let out = out.map_err(|error| format!("{call}: {error}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{call} failed: {}", stderr.trim()));
    }
    serde_json::from_slice(&out.stdout).map_err(|error| format!("{call}: {error}"))
}

pub(crate) fn sha7(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

fn level(pass: bool) -> &'static str {
    if pass {
        "PASS"
    } else {
        "FAIL"
    }
}

/// The commit id of a comment that is `/approve <head>`.
pub(crate) fn head_approval(body: &str) -> Option<&str> {
    // The whole id: whoever controls the branch can forge a commit sharing a short prefix.
    // Only a bare commit id is echoed back: anyone can comment on a public PR.
    body.strip_prefix("/approve ").filter(|sha| {
        sha.len() == 40 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The login behind a comment that is `/approve <head>`, a human's verdict on the head.
/// A comment rather than an approving review, which GitHub refuses the PR's own author. Err says
/// why each other such comment does not count.
fn human_approval(comments: &Value, head: &str) -> Result<String, Vec<String>> {
    let mut refused = Vec::new();
    for comment in comments["nodes"].as_array().into_iter().flatten() {
        let body = comment["body"].as_str().unwrap_or_default().trim();
        let Some(sha) = head_approval(body) else {
            continue;
        };
        let login = comment["author"]["login"].as_str().unwrap_or_default();
        let association = comment["authorAssociation"].as_str().unwrap_or_default();
        if comment["author"]["__typename"] != "User" {
            refused.push(format!("the /approve by {login} is not a human's"));
        } else if !["OWNER", "MEMBER", "COLLABORATOR"].contains(&association) {
            refused.push(format!(
                "{login} is no owner, member or collaborator ({association})"
            ));
        } else if !comment["editor"].is_null() {
            // Who can edit the comment can move an old approval onto a new head.
            refused.push(format!(
                "the /approve by {login} was edited; post a new comment"
            ));
        } else if sha != head {
            refused.push(format!("{login} approved {sha}, not the head {head}"));
        } else {
            return Ok(login.to_owned());
        }
    }
    Err(refused)
}

/// Whether the review bot wrote the comment and nobody else last edited it.
fn bots_own(comment: &Value) -> bool {
    let bot = |actor: &Value| actor["login"] == "github-actions";
    let author = &comment["author"];
    let edited_by_other = !comment["editor"].is_null() && !bot(&comment["editor"]);
    author["__typename"] == "Bot" && bot(author) && !edited_by_other
}

/// The JSON of a hidden line the poster writes, `<!-- review-<kind>:{..} -->`.
fn hidden_record(line: &str, kind: &str) -> Option<Value> {
    let record = line
        .strip_prefix("<!-- review-")?
        .strip_prefix(kind)?
        .strip_prefix(':')?
        .strip_suffix(" -->")?;
    serde_json::from_str(record).ok()
}

/// The round a summary comment records on its second line, as `(number, time, commit id)`. The
/// poster edits one comment a round, so one anyone else wrote or last edited counts for nothing.
fn summary_round(comment: &Value) -> Option<(u64, String, String)> {
    if !bots_own(comment) {
        return None;
    }
    let mut lines = comment["body"].as_str()?.lines();
    if lines.next()? != "<!-- claude-review-summary -->" {
        return None;
    }
    let record = hidden_record(lines.next()?, "round")?;
    let text = |key: &str| record[key].as_str().map(str::to_owned);
    Some((record["round"].as_u64()?, text("at")?, text("sha")?))
}

/// How many of the `count` importants the head's status counts a listed login's 👎 ruled false
/// positives. The ids counted are those of the summary comment's hidden line, when `judged`
/// accepts the commit it names, they are `count` in number and they were written after
/// `fell_back`, the last round that could not write the comment and so left another round's ids
/// there. One is ruled when each of the bot's inline comments marked with it has such a 👎, and
/// one someone else edited has none. Each listing of a ruled id is taken off, which holds because
/// the poster gives every counted entry of a PR an id of its own (`describeApart`, new and carried
/// alike); an id counted more often than it has comments is ruled for none of them.
/// `logins` is read only when a counted finding has a 👎 at all.
fn ruled_out(
    pull: &Value,
    count: u64,
    judged: impl Fn(&str) -> bool,
    fell_back: &str,
    logins: &dyn Fn() -> Vec<String>,
) -> u64 {
    let counted = ["opening", "comments"]
        .iter()
        .filter_map(|end| pull[end]["nodes"].as_array())
        .flatten()
        .filter_map(|comment| Some((summary_round(comment)?.0, comment["body"].as_str()?)))
        .max_by_key(|(round, _)| *round)
        .and_then(|(_, body)| body.lines().find_map(|line| hidden_record(line, "counted")))
        .filter(|record| record["at"].as_str() > Some(fell_back))
        .filter(|record| record["sha"].as_str().is_some_and(judged));
    let Some(ids) = counted
        .as_ref()
        .and_then(|record| record["ids"].as_array())
        .filter(|ids| ids.len() as u64 == count)
    else {
        return 0;
    };
    // The marker is the comment's first line: a finding's text can quote one further down.
    let marked: Vec<(Value, &[Value])> = pull["reviewThreads"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|thread| &thread["comments"]["nodes"][0])
        .filter(|comment| comment["author"]["__typename"] == "Bot")
        .filter(|comment| comment["author"]["login"] == "github-actions")
        .filter_map(|comment| {
            let marker = hidden_record(comment["body"].as_str()?.lines().next()?, "finding")?;
            let reactions = comment["reactions"]["nodes"]
                .as_array()
                .filter(|_| bots_own(comment));
            Some((
                marker["id"].clone(),
                reactions.map_or(&[][..], Vec::as_slice),
            ))
        })
        .filter(|(id, _)| ids.contains(id))
        .collect();
    if marked.iter().all(|(_, reactions)| reactions.is_empty()) {
        return 0;
    }
    let logins = logins();
    let listed = |reaction: &Value| {
        reaction["user"]["login"]
            .as_str()
            .is_some_and(|login| logins.contains(&login.to_lowercase()))
    };
    let ruled = |id: &Value| {
        let threads: Vec<_> = marked.iter().filter(|(marked, _)| marked == id).collect();
        // A counted entry with no comment of its own is not what a 👎 was given to.
        let entries = ids.iter().filter(|other| *other == id).count();
        !threads.is_empty()
            && entries <= threads.len()
            && threads
                .iter()
                .all(|(_, reactions)| reactions.iter().any(listed))
    };
    ids.iter().filter(|id| ruled(id)).count() as u64
}

/// One PR's verdict: a `(level, check, detail)` per printed line, and the counts behind them.
pub(crate) struct Report {
    pub rows: Vec<(&'static str, &'static str, String)>,
    pub failed: usize,
    /// The red runs, as `name=CONCLUSION`.
    pub red: Vec<String>,
    pub pending: usize,
    /// The review threads: `(unresolved, all)`.
    pub threads: (usize, u64),
    /// The checks with a run on the head: none yet on a head CI has not reached.
    pub checks: usize,
    /// Every check was read and none is red or pending.
    pub green: bool,
    pub rounds: usize,
    /// The newest review round, as `(time, commit id)`.
    pub newest: Option<(String, String)>,
    /// The head's status keeps the verdict of the newest round's commit, so the head needs no review of its own.
    pub kept: bool,
    /// The head's count of importants, while a full pass's verdict holds one.
    pub importants: Option<u64>,
}

/// A key of the default branch's profile. Read through the contents API with no `ref`, which
/// answers from the default branch: neither the PR's copy nor a local ref, which a worker can
/// move, counts. None when the key is unset or the read fails.
fn default_setting(key: &str) -> Option<String> {
    let reply = gh_json(&[
        "api",
        "repos/{owner}/{repo}/contents/.claude/project.env",
        "--jq",
        r#"{text: (.content | gsub("\n"; "") | @base64d)}"#,
    ])
    .ok()?;
    let profile = Config::parse(reply["text"].as_str().unwrap_or_default());
    // A comment after the value, which the shell and the preflight drop, is dropped here too.
    let value = profile.own(key)?.split('#').next()?;
    Some(value.trim().trim_matches(['"', '\'']).to_owned())
}

/// Whether the default branch's profile turns the review's small-PR skip on.
pub(crate) fn small_skip_set() -> bool {
    default_setting("REVIEW_SMALL_PR_LINES")
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|lines| lines > 0)
}

/// The logins whose 👎 rules a finding a false positive, lowercased, each with one leading `@`
/// dropped: none unless the default branch's profile lists them in `REVIEW_DISLIKE_LOGINS`.
pub(crate) fn dislike_logins() -> Vec<String> {
    logins(&default_setting("REVIEW_DISLIKE_LOGINS").unwrap_or_default())
}

/// The logins a setting lists, lowercased, each with one leading `@` dropped.
pub(crate) fn logins(listed: &str) -> Vec<String> {
    listed
        .to_lowercase()
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(|login| login.strip_prefix('@').unwrap_or(login))
        .filter(|login| !login.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Judge one PR from its `PR_FIELDS` JSON and its `HEAD_STATE` reply. `small_skip` is asked
/// only about a head the review left as small, and `logins` only about a counted finding with
/// a 👎.
pub(crate) fn evaluate(
    pr: &Value,
    state: &Value,
    waived: &[String],
    small_skip: &dyn Fn() -> bool,
    logins: &dyn Fn() -> Vec<String>,
) -> Report {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let (head, branch) = (text(&pr["headRefOid"]), text(&pr["headRefName"]));
    let (title, body) = (text(&pr["title"]), text(&pr["body"]));
    let mut rows = vec![(
        "INFO",
        "pr",
        format!(
            "#{} {} {} {branch} {title}",
            pr["number"],
            text(&pr["state"]),
            sha7(&head)
        ),
    )];

    let draft = pr["isDraft"] == true;
    let detail = if draft {
        "still a draft"
    } else {
        "marked ready for review"
    };
    rows.push((level(!draft), "draft", detail.to_owned()));

    let status = &state["object"]["status"]["context"];
    let description = text(&status["description"]);
    // A status belongs to the commit, which two PRs can share; its link names the PR.
    let own = text(&status["targetUrl"]).ends_with(&format!("?pr={}", pr["number"]));
    let reviewed = own && status["state"] == "SUCCESS";
    let foreign = !own && status["state"] == "SUCCESS";
    let kept_from = description
        .strip_prefix("Verdict kept from ")
        .filter(|_| reviewed)
        .and_then(|rest| rest.split_once("; "))
        .map(|(named, _)| named);
    // A success posted for this PR is the bot's verdict, which no comment overrides.
    let human = if reviewed {
        Err(Vec::new())
    } else {
        human_approval(&state["pullRequest"]["comments"], &head)
    };
    let by_human = human.as_ref().ok().map(|login| {
        format!("; passed by a human approval, the /approve comment of {login} on the head")
    });
    // A round is counted by the record of the poster's summary comment, or, when the comment
    // could not be written, by a bot review whose body opens with the poster's heading: the
    // reviews that only carry inline comments do not open with it. The comment can be older than
    // the last 100 comments, or newer than the first 100, so both ends are read.
    let mut rounds: Vec<(String, String)> = pr["reviews"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|review| {
            ["github-actions", "github-actions[bot]"]
                .contains(&text(&review["author"]["login"]).as_str())
                && text(&review["body"]).starts_with("## Claude code review")
        })
        .map(|review| (text(&review["submittedAt"]), text(&review["commit"]["oid"])))
        .collect();
    let fell_back = rounds.iter().map(|round| round.0.clone()).max();
    let records: Vec<_> = ["opening", "comments"]
        .iter()
        .filter_map(|end| state["pullRequest"][end]["nodes"].as_array())
        .flatten()
        .filter_map(summary_round)
        .collect();
    let recorded = records.iter().map(|record| record.0).max().unwrap_or(0);
    let round_count = rounds.len() + recorded as usize;
    rounds.extend(records.into_iter().map(|(_, at, sha)| (at, sha)));
    rounds.sort_by(|a, b| a.0.cmp(&b.0));
    // What lets the review's three lines pass without a success posted for this PR.
    let stand_in = by_human.or_else(|| {
        // A round's importants outlive its record on ci/review-metrics, which can fail to
        // persist, so a posted round rules the skip out.
        let small = rounds.is_empty()
            && status["state"] == "PENDING"
            && description.starts_with("Not reviewed (small): ")
            && own
            && small_skip();
        small.then(|| {
            "; passed as a small PR, which REVIEW_SMALL_PR_LINES leaves unreviewed".to_owned()
        })
    });
    let judge = |check, pass: bool, detail: String| match &stand_in {
        Some(verdict) => ("PASS", check, detail + verdict),
        None => (level(pass), check, detail),
    };

    let mut runs: BTreeMap<(String, String), Vec<&Value>> = BTreeMap::new();
    let mut red_statuses = 0;
    let contexts = &state["object"]["statusCheckRollup"]["contexts"];
    let listed = contexts["nodes"].as_array().map_or(&[][..], Vec::as_slice);
    for context in listed {
        if context["__typename"] == "StatusContext" {
            let stood_in = stand_in.is_some() && context["context"] == "claude-review";
            red_statuses += usize::from(context["state"] != "SUCCESS" && !stood_in);
        } else {
            let workflow = &context["checkSuite"]["workflowRun"]["workflow"]["name"];
            let check = (text(workflow), text(&context["name"]));
            runs.entry(check).or_default().push(context);
        }
    }
    let on_waived_branch = waived.contains(&branch);
    let (mut judged, mut size_waived) = (0, false);
    let (mut pending, mut failed) = (Vec::new(), Vec::new());
    for ((workflow, name), group) in &runs {
        // GitHub gates on the latest run of a check per event, so a run a later one replaced
        // is not judged: a cancelled run once a newer one started, any other run once a newer
        // one of its own event started after it ended. A concurrency group cancels across
        // events, hence no event test for a cancelled run. Runs of two events (the push and the
        // pull_request run of one job) both count, like two runs side by side. A skipped run
        // did no work: it replaces no run, so it excuses no cancelled run and hides no failure.
        let live: Vec<_> = group
            .iter()
            .filter(|run| run["conclusion"] != "SKIPPED")
            .collect();
        let red = live
            .iter()
            .filter(|run| {
                !live.iter().any(|newer| {
                    let started = text(&newer["startedAt"]);
                    started > text(&run["startedAt"])
                        && (run["conclusion"] == "CANCELLED"
                            || newer["checkSuite"]["workflowRun"]["event"]
                                == run["checkSuite"]["workflowRun"]["event"]
                                && started >= text(&run["completedAt"]))
                })
            })
            .map(|run| text(&run["conclusion"]))
            .find(|conclusion| !["SUCCESS", "NEUTRAL"].contains(&conclusion.as_str()));
        let running = group.iter().any(|run| run["status"] != "COMPLETED");
        // The workflow and job of pr-size.yml, which knows nothing of the local waiver
        // file and so goes red on a waived branch too.
        if !running
            && on_waived_branch
            && (workflow.as_str(), name.as_str()) == ("PR Size", "PR size")
            && red.as_deref() == Some("FAILURE")
        {
            size_waived = true;
            continue;
        }
        judged += 1;
        if running {
            pending.push(format!("{name}=PENDING"));
        } else if let Some(conclusion) = red {
            failed.push(format!("{name}={conclusion}"));
        }
    }
    if size_waived {
        let detail = "the size-waiver file lists this branch, so its failed PR size is left out";
        rows.push(("WARN", "checks", detail.to_owned()));
    }
    // A head with more checks than one page holds would be judged on the first page alone.
    let total = contexts["totalCount"].as_u64().unwrap_or(0);
    let all_listed = listed.len() as u64 >= total;
    let green = all_listed && failed.is_empty() && pending.is_empty();
    let detail = if !all_listed {
        format!("only {} of {total} checks were read", listed.len())
    } else if green {
        format!("all {judged} check runs are green")
    } else {
        format!(
            "{} of {judged} check runs are red or pending: {}",
            failed.len() + pending.len(),
            [failed.as_slice(), pending.as_slice()].concat().join(", ")
        )
    };
    rows.push((level(green), "checks", detail));

    let mut detail = match status["state"].as_str() {
        Some(state) => format!("{state} ({description})"),
        None => "no status on the head".to_owned(),
    };
    if foreign {
        detail += "; not posted for this PR";
    }
    for reason in human.as_ref().err().into_iter().flatten() {
        detail += &format!("; {reason}");
    }
    rows.push(judge("claude-review", reviewed, detail));

    let newest = rounds.last().cloned();
    let kept = newest
        .as_ref()
        .is_some_and(|(_, oid)| kept_from == Some(oid.as_str()));
    let (on_head, mut detail) = match &newest {
        None => (false, "the review bot has posted no review".to_owned()),
        Some((at, oid)) if *oid == head => (true, format!("reviewed at {at}, on the head commit")),
        // CI keeps a verdict on a head it posts no review on: the status names the reviewed head.
        Some((at, oid)) if kept => (
            true,
            format!("verdict kept by CI; last round {at} on {}", sha7(oid)),
        ),
        Some((_, oid)) => {
            let last = if oid.is_empty() { "?" } else { sha7(oid) };
            let why = match kept_from {
                Some(named) => {
                    // Two commits can share 7 characters, and an older status names no more than
                    // those: print both ids as recorded then, not the same one twice.
                    let (named, last) = if sha7(named) == last {
                        (named, oid.as_str())
                    } else {
                        (sha7(named), last)
                    };
                    format!("the status keeps the verdict of {named}, but the last round is on {last}; comment @claude review")
                }
                None => format!("last reviewed on {last}, but the head is {}", sha7(&head)),
            };
            (false, why)
        }
    };
    if !on_head && !reviewed && stand_in.is_none() {
        detail += &format!("; to pass on your own verdict, comment: /approve {head}");
    }
    rows.push(judge("review", on_head, detail));

    // The count comes from the status, not from a review body. The poster computes it from
    // the findings it posted, while a body carries finding text that can quote a count line;
    // and a quick or area-restricted pass posts a body without being the head's verdict,
    // which only the status of a full pass is.
    // A kept verdict reads `Verdict kept from <sha>; <count text>`: the count is the text after
    // the last `; `, the whole description when there is none.
    let counted = description.rsplit("; ").next().unwrap_or(&description);
    let importants = match counted.strip_suffix(" important finding(s)") {
        _ if !reviewed => None,
        Some(count) => count.parse::<u64>().ok(),
        None => (counted == "no blocking issues").then_some(0),
    };
    let ruled = match importants {
        Some(count) if count > 0 => ruled_out(
            &state["pullRequest"],
            count,
            |sha| sha == head || kept_from == Some(sha),
            fell_back.as_deref().unwrap_or_default(),
            logins,
        ),
        _ => 0,
    };
    let importants = importants.map(|count| count - ruled);
    let mut detail = match importants {
        Some(0) => "no blocking important in the head's verdict".to_owned(),
        Some(count) => format!("{count} blocking important finding(s) in the head's verdict"),
        None if reviewed => format!("the status counts no importants: {description}"),
        None if foreign => "no verdict on the head: not posted for this PR".to_owned(),
        None if description.is_empty() => "no verdict on the head".to_owned(),
        None => format!("no verdict on the head: {description}"),
    };
    if ruled > 0 {
        detail += &format!("; {ruled} ruled a false positive by 👎");
    }
    rows.push(judge("importants", importants == Some(0), detail));

    let threads = &state["pullRequest"]["reviewThreads"];
    let total = threads["totalCount"].as_u64().unwrap_or(0);
    let read = threads["nodes"].as_array().map_or(&[][..], Vec::as_slice);
    let open = read
        .iter()
        .filter(|thread| thread["isResolved"] != true)
        .count();
    let all_read = read.len() as u64 >= total;
    let detail = if all_read {
        format!("{open} of {total} threads unresolved")
    } else {
        format!("only {} of {total} threads were read", read.len())
    };
    rows.push((level(all_read && open == 0), "threads", detail));

    let merge = text(&pr["mergeStateStatus"]);
    // GitHub reports UNSTABLE, not CLEAN, for a PR it can merge while a run it lists is not a
    // success, the waived size and a run a newer one replaced included: it passes when the
    // checks row excused every such run. A draft reports DRAFT, which the draft check
    // already fails: passing it here lets a draft that is otherwise ready fail on that check
    // alone.
    let mergeable =
        merge == "CLEAN" || merge == "DRAFT" || (merge == "UNSTABLE" && green && red_statuses == 0);
    rows.push((level(mergeable), "merge-state", merge));

    let wrong = body_layout(&body);
    let detail = if wrong.is_empty() {
        "the four headings, the closing line and the Proof line are there, with no \"Generated with\" footer".to_owned()
    } else {
        wrong.join(", ")
    };
    rows.push((level(wrong.is_empty()), "body", detail));

    let dashes = dash_hits(&[("title", &title), ("body", &body)]);
    let detail = if dashes.is_empty() {
        "no U+2014 or U+2013 in the title or body".to_owned()
    } else {
        dashes.join(", ")
    };
    rows.push((level(dashes.is_empty()), "dashes", detail));

    Report {
        rows,
        failed: failed.len(),
        red: failed,
        pending: pending.len(),
        threads: (open, total),
        checks: runs.len(),
        green,
        rounds: round_count,
        newest,
        kept,
        importants,
    }
}

/// Read `HEAD_STATE` for PR `number` at commit `head`: the `repository` object of the reply.
pub(crate) fn head_state(number: u64, head: &str) -> Result<Value, String> {
    let (n, oid, query) = (
        format!("n={number}"),
        format!("oid={head}"),
        format!("query={HEAD_STATE}"),
    );
    let mut reply = gh_json(&[
        "api",
        "graphql",
        "-F",
        "owner={owner}",
        "-F",
        "name={repo}",
        "-F",
        &n,
        "-f",
        &oid,
        "-f",
        &query,
    ])?;
    let state = reply["data"]["repository"].take();
    // A reply without the thread count would read as a PR with no open thread.
    if state["pullRequest"]["reviewThreads"]["totalCount"].is_u64() {
        Ok(state)
    } else {
        Err(format!(
            "gh api graphql listed no review threads for #{number}"
        ))
    }
}

/// The branches the user let past the size cap, which pre-push reads from the same file.
pub(crate) fn waived_branches() -> Vec<String> {
    let common = git(".", &["rev-parse", "--git-common-dir"]).unwrap_or_default();
    let waiver = std::fs::read_to_string(format!("{common}/size-waiver")).unwrap_or_default();
    waiver.lines().map(str::to_owned).collect()
}

/// Make a row safe to print: the PR's author writes the title and the branch name, so a raw
/// newline there could fake a second row, a verdict included, and other control bytes could
/// drive the reader's terminal.
pub(crate) fn clean(row: &str) -> String {
    row.chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .filter(|c| c == &'\t' || !(c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')))
        .collect()
}

pub fn run(args: &[String]) {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["--body-file", file] => check_draft(file, None),
        ["--body-file", file, "--branch", branch] => check_draft(file, Some(branch)),
        _ => {}
    }
    let number = match args[..] {
        [pr] => pr.strip_prefix('#').unwrap_or(pr).parse::<u64>().ok(),
        _ => None,
    };
    let Some(number) = number else {
        eprintln!("{USAGE}");
        exit(2)
    };
    let read = gh_json(&["pr", "view", &number.to_string(), "--json", PR_FIELDS]).and_then(|pr| {
        let state = head_state(number, pr["headRefOid"].as_str().unwrap_or_default())?;
        Ok((pr, state))
    });
    let (pr, state) = read.unwrap_or_else(|error| {
        eprintln!("ready-check: {error}");
        exit(2)
    });
    let rows = evaluate(
        &pr,
        &state,
        &waived_branches(),
        &small_skip_set,
        &dislike_logins,
    )
    .rows;
    for (level, check, detail) in &rows {
        println!("{}", clean(&format!("{level} {check}: {detail}")));
    }
    let failed = rows.iter().any(|(level, _, _)| *level == "FAIL");
    println!("VERDICT: {}", level(!failed));
    exit(i32::from(failed))
}
