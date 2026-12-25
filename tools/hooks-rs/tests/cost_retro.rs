mod common;

use common::{git, hook, run, write, Output, TempDir};
use serde_json::{json, Value};

// In every message, path and name of the fixtures: the report must never hold it.
const SECRET: &str = "zq-private";

// Invented: at 1000 USD per million tokens, 1000 tokens cost 1.00.
const PRICES: &str = "# invented
m-a 1000 2000 3000 4000 5000
m-a:long 10000 20000 30000 40000 50000
m-a:fast 2000 4000 6000 8000 10000
m-b 10000 20000 30000 40000 50000
";

/// Input, 5-minute write, 1-hour write, cache read and output.
fn usage(tokens: [u64; 5]) -> Value {
    let [input, write_5m, write_1h, read, output] = tokens;
    json!({
        "input_tokens": input,
        "output_tokens": output,
        "cache_read_input_tokens": read,
        "cache_creation_input_tokens": write_5m + write_1h,
        "cache_creation": {
            "ephemeral_5m_input_tokens": write_5m,
            "ephemeral_1h_input_tokens": write_1h,
        },
    })
}

fn input(tokens: u64) -> Value {
    usage([tokens, 0, 0, 0, 0])
}

struct Session {
    id: &'static str,
    cwd: String,
    branch: &'static str,
}

impl Session {
    fn new(id: &'static str, dir: &str, branch: &'static str) -> Session {
        let cwd = format!("/{SECRET}/{dir}");
        Session { id, cwd, branch }
    }

    fn record(&self, kind: &str, time: &str) -> Value {
        json!({
            "type": kind, "sessionId": self.id, "cwd": self.cwd, "gitBranch": self.branch,
            "timestamp": format!("{time}T10:00:00Z"), "isSidechain": false,
        })
    }

    fn answer(&self, id: &str, time: &str, model: &str, usage: Value) -> Value {
        let mut record = self.record("assistant", time);
        record["message"] = json!({
            "id": id, "model": model, "usage": usage,
            "content": [{"type": "tool_use", "name": "Bash", "input": {"command": SECRET}}],
        });
        record
    }

    fn link(&self, number: u64, time: &str) -> Value {
        json!({
            "type": "pr-link", "sessionId": self.id, "prNumber": number,
            "prUrl": SECRET, "timestamp": format!("{time}T10:00:00Z"),
        })
    }

    fn named(&self, name: &str) -> Value {
        json!({"type": "agent-name", "sessionId": self.id, "agentName": name})
    }

    fn compacted(&self, uuid: &str, time: &str) -> Value {
        let mut record = self.record("system", time);
        record["subtype"] = json!("compact_boundary");
        record["uuid"] = json!(uuid);
        record["content"] = json!(SECRET);
        record
    }
}

fn retro(test: &str, files: &[(&str, &[Value])], prices: Option<&str>) -> Output {
    let tmp = TempDir::new(&format!("retro-{test}"));
    for (name, records) in files {
        let lines: String = records.iter().map(|r| r.to_string() + "\n").collect();
        write(&tmp.path().join("logs").join(name), &lines);
    }
    let mut command = hook("cost-retro");
    command
        .arg("--dir")
        .arg(tmp.path().join("logs"))
        .current_dir(tmp.path());
    if let Some(prices) = prices {
        write(&tmp.path().join("prices.tsv"), prices);
        command.arg("--prices").arg("prices.tsv");
    }
    let out = run(&mut command, "");
    assert!(!out.text().contains(SECRET), "{}", out.text());
    out
}

/// The rows of one of the two tables, without its heading line.
fn table<'a>(out: &'a Output, heading: &str) -> Vec<&'a str> {
    assert_eq!(out.code, 0, "{}", out.text());
    out.stdout
        .lines()
        .skip_while(|line| !line.starts_with(&format!("{heading}\t")))
        .skip(1)
        .take_while(|line| !line.is_empty())
        .collect()
}

#[test]
fn costs_each_month_and_pr_by_session_and_model() {
    let lead = Session::new("l", "main", "main");
    let worker = Session::new("w", "repo/.worktrees/issue-1", "feature/a");
    let other = Session::new("o", "main", "topic");

    let mut advised = usage([2000, 1000, 1000, 1000, 1000]);
    let mut first = usage([1000, 1000, 1000, 1000, 1000]);
    first["type"] = json!("message");
    let mut advisor = usage([1000, 0, 0, 0, 1000]);
    advisor["type"] = json!("advisor_message");
    advisor["model"] = json!("m-b");
    let mut last = input(1000);
    last["type"] = json!("message");
    advised["iterations"] = json!([first, advisor, last]);
    // One response is written as several records with the same usage.
    let split = worker.answer("r1", "2026-12-01", "m-a", advised);

    let mut side = worker.answer("r4", "2026-12-01", "m-a", input(3000));
    side["isSidechain"] = json!(true);

    let worked = [
        worker.named(&format!("{SECRET}-1")),
        split.clone(),
        split.clone(),
        worker.link(7, "2026-12-02"),
        worker.answer("r2", "2026-12-03", "m-a", input(2000)),
        worker.compacted("c1", "2026-12-03"),
        worker.link(9, "2026-12-04"),
        worker.answer("r3", "2026-12-05", "m-a", input(100)),
    ];
    // A resumed session copies the records it carries on from.
    let resumed = [split, worker.compacted("c1", "2026-12-03")];
    let led = [
        lead.named("lead-repo"),
        lead.answer("r5", "2026-11-30", "m-a", input(4000)),
        lead.link(9, "2026-12-04"),
    ];
    let out = retro(
        "groups",
        &[
            ("p/w.jsonl", &worked),
            ("p/w2.jsonl", &resumed),
            ("p/w/subagents/agent-1.jsonl", &[side]),
            ("p/l.jsonl", &led),
            (
                "p/o.jsonl",
                &[other.answer("r6", "2026-11-01", "m-a", input(5000))],
            ),
        ],
        Some(PRICES),
    );

    assert!(
        out.stdout
            .starts_with("3 sessions, 8 requests, 1 compactions\n"),
        "{}",
        out.text()
    );
    assert_eq!(
        table(&out, "month"),
        [
            "2026-11\tall\tall\t2\t9000\t0\t0\t0\t0\t9.00\t0.00\t0",
            "2026-11\tlead\tm-a\t1\t4000\t0\t0\t0\t0\t4.00\t0.00\t0",
            "2026-11\tother\tm-a\t1\t5000\t0\t0\t0\t0\t5.00\t0.00\t0",
            "2026-12\tall\tall\t6\t8100\t2000\t1000\t1000\t1000\t81.10\t4.00\t1",
            "2026-12\tsubagent\tm-a\t1\t3000\t0\t0\t0\t0\t3.00\t0.00\t0",
            "2026-12\tworker\tm-a\t4\t4100\t1000\t1000\t1000\t1000\t18.10\t4.00\t1",
            "2026-12\tworker\tm-b\t1\t1000\t1000\t0\t0\t0\t60.00\t0.00\t0",
        ]
    );
    assert_eq!(
        table(&out, "PR or branch"),
        [
            "#7\tall\tall\t4\t6000\t2000\t1000\t1000\t1000\t79.00\t4.00\t0",
            "#7\tsubagent\tm-a\t1\t3000\t0\t0\t0\t0\t3.00\t0.00\t0",
            "#7\tworker\tm-a\t2\t2000\t1000\t1000\t1000\t1000\t16.00\t4.00\t0",
            "#7\tworker\tm-b\t1\t1000\t1000\t0\t0\t0\t60.00\t0.00\t0",
            "#9\tall\tall\t2\t2100\t0\t0\t0\t0\t2.10\t0.00\t1",
            "#9\tworker\tm-a\t2\t2100\t0\t0\t0\t0\t2.10\t0.00\t1",
            "main\tall\tall\t1\t4000\t0\t0\t0\t0\t4.00\t0.00\t0",
            "main\tlead\tm-a\t1\t4000\t0\t0\t0\t0\t4.00\t0.00\t0",
            "topic\tall\tall\t1\t5000\t0\t0\t0\t0\t5.00\t0.00\t0",
            "topic\tother\tm-a\t1\t5000\t0\t0\t0\t0\t5.00\t0.00\t0",
        ]
    );
}

#[test]
fn a_model_with_no_price_is_unpriced_never_free() {
    let session = Session::new("s", "main", "topic");
    let mut fast = input(1000);
    fast["speed"] = json!("fast");
    let records = [
        session.answer("1", "2026-12-01", "m-a-20260101", input(1000)),
        session.answer("2", "2026-12-01", "m-new", input(1000)),
        // It has no fast price, though it has a standard one.
        session.answer("3", "2026-12-01", "m-b", fast),
        session.answer("4", "2026-12-01", "<synthetic>", input(0)),
    ];
    let out = retro("unpriced", &[("a.jsonl", &records)], Some(PRICES));

    assert_eq!(
        table(&out, "month"),
        [
            "2026-12\tall\tall\t3\t3000\t0\t0\t0\t0\t1.00+unpriced\t0.00+unpriced\t0",
            "2026-12\tother\tm-a-20260101\t1\t1000\t0\t0\t0\t0\t1.00\t0.00\t0",
            "2026-12\tother\tm-b\t1\t1000\t0\t0\t0\t0\tunpriced\tunpriced\t0",
            "2026-12\tother\tm-new\t1\t1000\t0\t0\t0\t0\tunpriced\tunpriced\t0",
        ]
    );
}

#[test]
fn a_long_prompt_fast_mode_and_us_inference_change_the_price() {
    let rows = |test: &str, usage: Value| {
        let session = Session::new("s", "main", "topic");
        let record = session.answer("1", "2026-12-01", "m-a", usage);
        let out = retro(test, &[("a.jsonl", &[record])], Some(PRICES));
        table(&out, "month")[0].to_owned()
    };
    // Cache reads count towards the prompt's length.
    assert_eq!(
        rows("long", usage([1000, 0, 0, 100_000, 0])),
        "2026-12\tall\tall\t1\t1000\t0\t0\t0\t100000\t4010.00\t4000.00\t0"
    );
    let mut fast = input(1000);
    fast["speed"] = json!("fast");
    assert_eq!(
        rows("fast", fast),
        "2026-12\tall\tall\t1\t1000\t0\t0\t0\t0\t2.00\t0.00\t0"
    );
    let mut us = input(1000);
    us["inference_geo"] = json!("us");
    assert_eq!(
        rows("us", us),
        "2026-12\tall\tall\t1\t1000\t0\t0\t0\t0\t1.10\t0.00\t0"
    );
}

#[test]
fn a_cache_write_with_no_split_counts_as_five_minutes() {
    let session = Session::new("s", "main", "topic");
    let mut unsplit = input(0);
    unsplit.as_object_mut().unwrap().remove("cache_creation");
    unsplit["cache_creation_input_tokens"] = json!(1000);
    let record = session.answer("1", "2026-12-01", "m-a", unsplit);
    let out = retro("unsplit", &[("a.jsonl", &[record])], Some(PRICES));

    assert_eq!(
        table(&out, "month")[0],
        "2026-12\tall\tall\t1\t0\t0\t1000\t0\t0\t2.00\t0.00\t0"
    );
}

#[test]
fn fast_mode_leaves_the_advisor_at_its_standard_price() {
    let session = Session::new("s", "main", "topic");
    let mut part = input(1000);
    part["type"] = json!("message");
    let mut advisor = input(1000);
    advisor["type"] = json!("advisor_message");
    advisor["model"] = json!("m-a");
    let mut fast = input(1000);
    fast["speed"] = json!("fast");
    fast["iterations"] = json!([part, advisor]);
    let record = session.answer("1", "2026-12-01", "m-a", fast);
    let out = retro("fast-advisor", &[("a.jsonl", &[record])], Some(PRICES));

    assert_eq!(
        table(&out, "month")[0],
        "2026-12\tall\tall\t2\t2000\t0\t0\t0\t0\t3.00\t0.00\t0"
    );
}

#[test]
fn the_configured_trunks_work_stays_under_its_name() {
    let tmp = TempDir::new("retro-trunk");
    let session = Session::new("s", "main", "develop");
    let lines: String = [
        session.answer("1", "2026-12-01", "m-a", input(1000)),
        session.link(7, "2026-12-02"),
    ]
    .iter()
    .map(|r| r.to_string() + "\n")
    .collect();
    write(&tmp.path().join("logs/a.jsonl"), &lines);
    write(
        &tmp.path().join(".claude/project.env"),
        "GIT_TRUNK=develop\n",
    );
    git(tmp.path(), &["init", "-q"]);
    let below = tmp.path().join("tools");
    std::fs::create_dir(&below).unwrap();
    let out = run(
        hook("cost-retro")
            .args(["--dir", "../logs"])
            .current_dir(&below),
        "",
    );

    let rows = table(&out, "PR or branch");
    assert!(rows[0].starts_with("develop\tall\t"), "{}", out.text());
}

#[test]
fn the_checked_in_prices_cover_the_current_models() {
    let session = Session::new("s", "main", "topic");
    let records: Vec<Value> = [
        "claude-fable-5-2",
        "claude-opus-5-6",
        "claude-opus-5-5",
        "claude-sonnet-5-6",
        "claude-sonnet-5-5",
        "claude-haiku-4-5-20251001",
    ]
    .iter()
    .map(|model| session.answer(model, "2026-12-01", model, input(100_000)))
    .collect();
    let out = retro("shipped", &[("a.jsonl", &records)], None);

    assert_eq!(
        table(&out, "month"),
        [
            "2026-12\tall\tall\t6\t600000\t0\t0\t0\t0\t2.10\t0.00\t0",
            "2026-12\tother\tclaude-fable-5-2\t1\t100000\t0\t0\t0\t0\t0.80\t0.00\t0",
            "2026-12\tother\tclaude-haiku-4-5-20251001\t1\t100000\t0\t0\t0\t0\t0.10\t0.00\t0",
            "2026-12\tother\tclaude-opus-5-5\t1\t100000\t0\t0\t0\t0\t0.40\t0.00\t0",
            "2026-12\tother\tclaude-opus-5-6\t1\t100000\t0\t0\t0\t0\t0.40\t0.00\t0",
            "2026-12\tother\tclaude-sonnet-5-5\t1\t100000\t0\t0\t0\t0\t0.20\t0.00\t0",
            "2026-12\tother\tclaude-sonnet-5-6\t1\t100000\t0\t0\t0\t0\t0.20\t0.00\t0",
        ]
    );
}

#[test]
fn the_checked_in_prices_charge_opus_5_6_fast_mode() {
    let session = Session::new("s", "main", "topic");
    // A different count for each rate, so no two rates can trade places unnoticed.
    let mut fast = usage([1_000_000, 2_000_000, 3_000_000, 4_000_000, 5_000_000]);
    fast["speed"] = json!("fast");
    let record = session.answer("1", "2026-12-01", "claude-opus-5-6", fast);
    let out = retro("shipped-fast", &[("a.jsonl", &[record])], None);

    assert_eq!(
        table(&out, "month")[1],
        "2026-12\tother\tclaude-opus-5-6\t1\t1000000\t5000000\t2000000\t3000000\t4000000\t277.60\t1.60\t0"
    );
}

#[test]
fn a_link_before_any_branch_claims_no_entry() {
    let session = Session::new("s", "main", "");
    let records = [
        session.link(7, "2026-12-02"),
        session.answer("1", "2026-12-01", "m-a", input(1000)),
    ];
    let out = retro("early-link", &[("a.jsonl", &records)], Some(PRICES));

    let rows = table(&out, "PR or branch");
    assert!(rows[0].starts_with("no branch\tall\t"), "{}", out.text());
}

#[test]
fn a_price_line_short_of_a_price_stops_the_run() {
    let session = Session::new("s", "main", "topic");
    let record = session.answer("1", "2026-12-01", "m-a", input(1000));
    let out = retro(
        "bad-prices",
        &[("a.jsonl", &[record])],
        Some("m-a 1 2 3 4\n"),
    );
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(
        out.text().contains("price line 1 needs five prices"),
        "{}",
        out.text()
    );
}
