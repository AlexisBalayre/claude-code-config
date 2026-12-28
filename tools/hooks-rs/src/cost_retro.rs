//! Price, from local transcripts, what sessions cost per month and per PR. It prints counts,
//! amounts, model names, and branch names or PR numbers, never anything a session wrote or read.

use crate::common::{project_dir, Config};
use crate::transcripts::{files, label, records, session};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::exit;

const PRICES: &str = include_str!("prices.tsv");
// A request with a longer prompt takes a model's ":long" prices, where it has them.
const LONG_PROMPT: u64 = 100_000;
const COLUMNS: &str = "session\tmodel\trequests\tinput\toutput\tcache write 5m\t\
    cache write 1h\tcache read\tcost USD\tcache read USD\tcompactions";

/// Input, 5-minute cache write, 1-hour cache write, cache read and output.
type Rate = [f64; 5];
type Tokens = [u64; 5];
const READ: usize = 3;

/// One request a model answered, or one compaction.
struct Entry {
    session: String,
    sidechain: bool,
    in_worktree: bool,
    branch: String,
    time: String,
    model: String,
    tokens: Tokens,
    // The whole cost and the cache reads' share; none for a model with no price.
    cost: Option<(f64, f64)>,
    compaction: bool,
}

#[derive(Default)]
struct History {
    entries: Vec<Entry>,
    // Sessions named as `claude-hooks lead` names them.
    leads: HashSet<String>,
    // The PRs each branch was linked to, with when.
    links: HashMap<String, Vec<(String, u64)>>,
    // Response ids and compaction ids: a response spans several records, and a resumed session
    // copies them into its own file.
    seen: HashSet<String>,
}

#[derive(Default)]
struct Sum {
    requests: u64,
    priced: u64,
    tokens: Tokens,
    usd: f64,
    read_usd: f64,
    compactions: u64,
}

impl Sum {
    fn add(&mut self, entry: &Entry) {
        if entry.compaction {
            self.compactions += 1;
            return;
        }
        self.requests += 1;
        for (sum, tokens) in self.tokens.iter_mut().zip(entry.tokens) {
            *sum += tokens;
        }
        if let Some((usd, read_usd)) = entry.cost {
            self.priced += 1;
            self.usd += usd;
            self.read_usd += read_usd;
        }
    }

    /// A sum over the priced requests, marked so an unpriced one never reads as free.
    fn amount(&self, usd: f64) -> String {
        match self.requests - self.priced {
            0 => format!("{usd:.2}"),
            _ if self.priced == 0 => "unpriced".to_owned(),
            _ => format!("{usd:.2}+unpriced"),
        }
    }

    fn row(&self) -> String {
        let [input, write_5m, write_1h, read, output] = self.tokens;
        format!(
            "{}\t{input}\t{output}\t{write_5m}\t{write_1h}\t{read}\t{}\t{}\t{}",
            self.requests,
            self.amount(self.usd),
            self.amount(self.read_usd),
            self.compactions
        )
    }
}

fn cannot_run(message: &str) -> ! {
    eprintln!("claude-hooks cost-retro: {message}");
    exit(2)
}

fn rates(table: &str) -> HashMap<String, Rate> {
    let mut rates = HashMap::new();
    for (number, line) in table.lines().enumerate() {
        let mut words = line.split_whitespace();
        let Some(model) = words.next().filter(|word| !word.starts_with('#')) else {
            continue;
        };
        let prices: Vec<f64> = words.filter_map(|word| word.parse().ok()).collect();
        let [input, write_5m, write_1h, read, output] = prices[..] else {
            cannot_run(&format!("price line {} needs five prices", number + 1));
        };
        rates.insert(model.to_owned(), [input, write_5m, write_1h, read, output]);
    }
    rates
}

/// The model without the date a full id ends with.
fn undated(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((name, date)) if date.len() == 8 && date.bytes().all(|c| c.is_ascii_digit()) => name,
        _ => model,
    }
}

fn price(
    rates: &HashMap<String, Rate>,
    model: &str,
    fast: bool,
    tokens: Tokens,
) -> Option<(f64, f64)> {
    let mut key = undated(model).to_owned();
    if fast {
        key.push_str(":fast");
    }
    let long = format!("{key}:long");
    let prompt: u64 = tokens[..=READ].iter().sum();
    if prompt > LONG_PROMPT && rates.contains_key(&long) {
        key = long;
    }
    let rate = rates.get(&key)?;
    let usd = |at: usize| tokens[at] as f64 * rate[at] / 1e6;
    Some(((0..rate.len()).map(usd).sum(), usd(READ)))
}

/// The parts of a response's usage that are billed apart, each with its model. The top-level
/// numbers leave out an advisor's tokens, which only `iterations` holds.
fn billed(message: &Value) -> Vec<(&Value, &str)> {
    let usage = &message["usage"];
    let model = message["model"].as_str().unwrap_or("unknown");
    match usage["iterations"].as_array().filter(|all| !all.is_empty()) {
        Some(iterations) => iterations
            .iter()
            .map(|part| (part, part["model"].as_str().unwrap_or(model)))
            .collect(),
        None => vec![(usage, model)],
    }
}

fn tokens(usage: &Value) -> Tokens {
    let count = |value: &Value| value.as_u64().unwrap_or(0);
    let split = &usage["cache_creation"];
    let write_5m = match split.is_object() {
        true => count(&split["ephemeral_5m_input_tokens"]),
        false => count(&usage["cache_creation_input_tokens"]),
    };
    [
        count(&usage["input_tokens"]),
        write_5m,
        count(&split["ephemeral_1h_input_tokens"]),
        count(&usage["cache_read_input_tokens"]),
        count(&usage["output_tokens"]),
    ]
}

fn read(path: &Path, rates: &HashMap<String, Rate>, history: &mut History) {
    let (mut branch, mut model) = (String::new(), String::from("unknown"));
    for record in records(path) {
        if let Some(on) = record["gitBranch"].as_str() {
            branch = label(on);
        }
        let time = record["timestamp"].as_str().unwrap_or_default();
        let entry = |model: &str, tokens, cost, compaction| Entry {
            session: session(&record, path),
            sidechain: record["isSidechain"] == true,
            in_worktree: record["cwd"]
                .as_str()
                .is_some_and(|cwd| cwd.contains("/.worktrees/")),
            branch: branch.clone(),
            time: time.to_owned(),
            model: label(model),
            tokens,
            cost,
            compaction,
        };
        match record["type"].as_str() {
            Some("agent-name") => {
                let name = record["agentName"].as_str().unwrap_or_default();
                if name == "lead" || name.starts_with("lead-") {
                    history.leads.insert(session(&record, path));
                }
            }
            // A link with no branch before it would claim every entry that has none.
            Some("pr-link") if !branch.is_empty() => {
                if let Some(number) = record["prNumber"].as_u64() {
                    let links = history.links.entry(branch.clone()).or_default();
                    links.push((time.to_owned(), number));
                }
            }
            Some("system") if record["subtype"] == "compact_boundary" => {
                let id = record["uuid"].as_str().unwrap_or_default();
                if history.seen.insert(id.to_owned()) {
                    let compacted = entry(&model, Tokens::default(), None, true);
                    history.entries.push(compacted);
                }
            }
            Some("assistant") => {
                let message = &record["message"];
                let id = message["id"]
                    .as_str()
                    .or_else(|| record["requestId"].as_str())
                    .or_else(|| record["uuid"].as_str())
                    .unwrap_or_default();
                if !history.seen.insert(id.to_owned()) {
                    continue;
                }
                let usage = &message["usage"];
                let us_only = if usage["inference_geo"] == "us" {
                    1.1
                } else {
                    1.0
                };
                for (part, by) in billed(message) {
                    let tokens = tokens(part);
                    // A record Claude Code writes itself, with no request behind it.
                    if tokens == Tokens::default() {
                        continue;
                    }
                    let advisor = part["type"] == "advisor_message";
                    if !advisor {
                        model = by.to_owned();
                    }
                    let fast = !advisor && usage["speed"] == "fast";
                    let cost = price(rates, by, fast, tokens)
                        .map(|(usd, read)| (usd * us_only, read * us_only));
                    history.entries.push(entry(by, tokens, cost, false));
                }
            }
            _ => {}
        }
    }
}

impl History {
    fn kind(&self, entry: &Entry) -> &'static str {
        if entry.sidechain {
            "subagent"
        } else if self.leads.contains(&entry.session) {
            "lead"
        } else if entry.in_worktree {
            "worker"
        } else {
            "other"
        }
    }

    /// The PR an entry worked toward: the next one its branch was linked to, else the last. The
    /// trunk's entries stay under its name, as a lead there links every PR it looks after.
    fn pr(&self, entry: &Entry, trunk: &str) -> String {
        let links = self
            .links
            .get(&entry.branch)
            .filter(|_| entry.branch != trunk);
        let link = links.and_then(|links| {
            links
                .iter()
                .find(|(time, _)| *time >= entry.time)
                .or(links.last())
        });
        match link {
            Some((_, number)) => format!("#{number}"),
            None if entry.branch.is_empty() => "no branch".to_owned(),
            None => entry.branch.clone(),
        }
    }

    fn table(&self, heading: &str, period: impl Fn(&Entry) -> String) {
        let mut sums: BTreeMap<(String, &str, &str), Sum> = BTreeMap::new();
        for entry in &self.entries {
            let period = period(entry);
            let own = (period.clone(), self.kind(entry), entry.model.as_str());
            sums.entry(own).or_default().add(entry);
            sums.entry((period, "all", "all")).or_default().add(entry);
        }
        println!("\n{heading}\t{COLUMNS}");
        for ((period, kind, model), sum) in sums {
            println!("{period}\t{kind}\t{model}\t{}", sum.row());
        }
    }
}

fn arguments(args: &[String]) -> (Option<PathBuf>, Option<PathBuf>) {
    let (mut dir, mut prices) = (None, None);
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match (flag.as_str(), args.next()) {
            ("--dir", Some(value)) => dir = Some(value.into()),
            ("--prices", Some(value)) => prices = Some(value.into()),
            _ => {
                cannot_run("usage: claude-hooks cost-retro [--dir <transcripts>] [--prices <file>]")
            }
        }
    }
    (dir, prices)
}

pub fn run(args: &[String]) {
    let (dir, prices) = arguments(args);
    let rates = match prices {
        Some(path) => rates(&std::fs::read_to_string(&path).unwrap_or_else(|error| {
            cannot_run(&format!("cannot read {}: {error}", path.display()))
        })),
        None => rates(PRICES),
    };
    let profile = Config::read_main(project_dir()).unwrap_or_else(|reason| {
        eprintln!("cost-retro: {reason} GIT_TRUNK comes from the environment, else it is main.");
        Config::parse("")
    });
    let trunk = Some(profile.get("GIT_TRUNK"))
        .filter(|trunk| !trunk.is_empty())
        .unwrap_or_else(|| "main".into());
    let mut history = History::default();
    for path in files(dir.as_deref()).unwrap_or_else(|error| cannot_run(&error)) {
        read(&path, &rates, &mut history);
    }
    for links in history.links.values_mut() {
        links.sort();
    }
    let sessions: HashSet<&str> = history.entries.iter().map(|e| e.session.as_str()).collect();
    let compactions = history.entries.iter().filter(|e| e.compaction).count();
    println!(
        "{} sessions, {} requests, {compactions} compactions",
        sessions.len(),
        history.entries.len() - compactions
    );
    history.table("month", |entry| {
        label(entry.time.get(..7).unwrap_or("unknown"))
    });
    history.table("PR or branch", |entry| history.pr(entry, &trunk));
}
