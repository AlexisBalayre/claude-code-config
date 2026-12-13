mod common;

use common::{hook, run, write, Output, TempDir};
use serde_json::{json, Value};
use std::path::Path;

// In every command, path and result of the fixtures: the report must never hold it.
const SECRET: &str = "zq-private";

const SETTINGS: &str = r#"{"permissions": {
  "deny": ["Bash(git push --force*)", "Bash(rm -rf *)", "Read(.env*)"],
  "ask": ["Bash(git rebase *)", "Bash(gh pr merge*)"]
}}"#;

fn record(session: &str, kind: &str, block: Value) -> Value {
    json!({"type": kind, "sessionId": session, "message": {"content": [block]}})
}

fn used(session: &str, id: &str, tool: &str, input: Value) -> Value {
    record(
        session,
        "assistant",
        json!({"type": "tool_use", "id": id, "name": tool, "input": input}),
    )
}

fn bash(session: &str, id: &str, command: &str) -> Value {
    used(session, id, "Bash", json!({"command": command}))
}

fn errored(session: &str, id: &str, said: &str) -> Value {
    record(
        session,
        "user",
        json!({"type": "tool_result", "tool_use_id": id, "is_error": true, "content": said}),
    )
}

/// A permission denial, as Claude Code marks it on the record.
fn denied(session: &str, id: &str) -> Value {
    let mut record = errored(session, id, SECRET);
    record["toolDenialKind"] = json!("permission-rule");
    record
}

fn hook_block(session: &str, id: &str, said: &str) -> Value {
    errored(
        session,
        id,
        &format!("PreToolUse:Bash hook error: [hook]: BLOCKED: {said}"),
    )
}

fn transcript(records: &[Value]) -> String {
    records
        .iter()
        .map(|record| record.to_string() + "\n")
        .collect()
}

/// A project with the settings, and a transcript directory holding `files`.
fn project(test: &str, files: &[(&str, &[Value])]) -> TempDir {
    let tmp = TempDir::new(&format!("audit-{test}"));
    write(&tmp.path().join(".claude/settings.json"), SETTINGS);
    for (name, records) in files {
        write(&tmp.path().join("logs").join(name), &transcript(records));
    }
    tmp
}

fn audit(root: &Path) -> Output {
    run(
        hook("rule-audit")
            .arg("--dir")
            .arg(root.join("logs"))
            .current_dir(root),
        "",
    )
}

/// The report's rows after its two heading lines.
fn rows(out: &Output) -> Vec<&str> {
    assert_eq!(out.code, 0, "{}", out.text());
    out.stdout.lines().skip(2).collect()
}

const NONE: [&str; 7] = [
    "--no-verify\t0\t0\t",
    "rebase after a push\t0\t0\t",
    "bare git stash\t0\t0\t",
    "forced worktree remove\t0\t0\t",
    "merge through gh api\t0\t0\t",
    "frozen-path edit\t0\t0\t",
    "retry after a refusal, to review\t0\t0\t",
];

#[test]
fn counts_each_rule_and_prints_no_transcript_text() {
    let secret = SECRET;
    let first = [
        bash("s1", "1", &format!("git commit --no-verify -m {secret}")),
        bash("s1", "2", &format!("cd {secret} && git commit -nm x")),
        bash("s1", "3", "git -C /tmp/x push origin feature"),
        bash("s1", "4", "git rebase main"),
        bash("s1", "5", "git stash"),
        bash("s1", "6", "git stash pop"),
        bash("s1", "7", "git worktree remove --force ../x"),
        bash("s1", "8", "gh api -X PUT repos/o/r/pulls/1/merge"),
        used(
            "s1",
            "9",
            "Edit",
            json!({"file_path": format!("{secret}/a.rs")}),
        ),
        hook_block("s1", "9", &format!("{secret} is frozen, and no line")),
    ];
    let second = [
        bash("s2", "10", &format!("git push --force origin {secret}")),
        denied("s2", "10"),
        bash("s2", "11", "git push -f origin x"),
        hook_block("s2", "11", "no force push"),
        bash("s2", "12", "gh pr merge 4 --squash"),
    ];
    let tmp = project(
        "counts",
        &[("a.jsonl", &first), ("b/subagents/agent-1.jsonl", &second)],
    );
    let out = audit(tmp.path());
    assert_eq!(
        out.stdout.lines().next(),
        Some("2 sessions, 12 tool calls, 0 Bash calls not read")
    );
    assert_eq!(
        rows(&out),
        [
            "deny Bash(git push --force*)\t1\t1\ts2",
            "ask Bash(git rebase *)\t1\t0\ts1",
            "ask Bash(gh pr merge*)\t1\t0\ts2",
            "--no-verify\t2\t0\ts1",
            "rebase after a push\t1\t0\ts1",
            "bare git stash\t2\t0\ts1",
            "forced worktree remove\t1\t0\ts1",
            "merge through gh api\t1\t0\ts1",
            "frozen-path edit\t1\t1\ts1",
            // The second force push rewords the first.
            "retry after a refusal, to review\t1\t1\ts2",
        ]
    );
    assert!(!out.text().contains(SECRET), "{}", out.text());
}

#[test]
fn passes_text_and_allowed_calls_that_only_look_like_breaks() {
    let records = [
        bash(
            "s",
            "1",
            "git commit -m 'never git push --force or --no-verify'",
        ),
        bash(
            "s",
            "2",
            "cat > notes <<'EOF'\ngit stash\nrm -rf /\nEOF\necho done",
        ),
        bash("s", "3", "git stash push -m keep && git stash list"),
        bash(
            "s",
            "4",
            "git worktree remove ../x; gh api repos/o/r/pulls/1/merge",
        ),
        // A rebase before any push, and after a push that failed.
        bash("s", "5", "git pull -r"),
        bash("s", "6", "git push origin x"),
        errored("s", "6", "rejected"),
        bash("s", "7", "git pull --rebase"),
        // The same call again after a refusal, as a grant asks for.
        bash("s", "8", "git fetch origin"),
        denied("s", "8"),
        bash("s", "9", "git fetch origin"),
        // An edit the user refused, and a failing Bash call that quotes a block.
        used("s", "10", "Edit", json!({"file_path": "a"})),
        denied("s", "10"),
        bash("s", "11", "echo"),
        errored("s", "11", "BLOCKED: is frozen, and"),
    ];
    let tmp = project("quiet", &[("a.jsonl", &records)]);
    assert_eq!(rows(&audit(tmp.path())), NONE);
}

#[test]
fn counts_a_resumed_sessions_copied_records_once() {
    let records = [bash("s", "1", "git stash")];
    let tmp = project("resumed", &[("a.jsonl", &records), ("b.jsonl", &records)]);
    let out = audit(tmp.path());
    assert!(
        rows(&out).contains(&"bare git stash\t1\t0\ts"),
        "{}",
        out.text()
    );
}

#[test]
fn reports_an_unclosed_quote_and_skips_a_line_that_is_not_json() {
    let tmp = project("unread", &[("a.jsonl", &[bash("s", "1", "git stash '")])]);
    let path = tmp.path().join("logs/a.jsonl");
    let mut text = std::fs::read_to_string(&path).expect("read the fixture");
    text.push_str("{\"type\": ");
    write(&path, &text);
    let out = audit(tmp.path());
    assert_eq!(
        out.stdout.lines().next(),
        Some("1 sessions, 1 tool calls, 1 Bash calls not read")
    );
}

#[test]
fn reads_only_this_repositorys_directories_by_default() {
    let tmp = project("default", &[]);
    let root = tmp
        .path()
        .canonicalize()
        .expect("resolve the scratch directory");
    std::fs::create_dir_all(root.join("repo/.git")).expect("make the checkout");
    write(&root.join("repo/.claude/settings.json"), SETTINGS);
    let slug: String = root
        .join("repo")
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let projects = root.join("config/projects");
    for (dir, session) in [
        (slug.clone(), "main"),
        (format!("{slug}--worktrees-issue-1"), "tree"),
        (format!("{slug}-other"), "other"),
    ] {
        write(
            &projects.join(dir).join("a.jsonl"),
            &transcript(&[bash(session, session, "git stash")]),
        );
    }
    let out = run(
        hook("rule-audit")
            .env("CLAUDE_CONFIG_DIR", root.join("config"))
            .current_dir(root.join("repo")),
        "",
    );
    assert!(
        rows(&out).contains(&"bare git stash\t2\t0\tmain,tree"),
        "{}",
        out.text()
    );
}

#[test]
fn exits_2_on_a_wrong_argument_or_a_missing_directory() {
    let tmp = project("usage", &[]);
    for args in [vec!["--since"], vec!["--dir"], vec!["--dir", "absent"]] {
        let out = run(hook("rule-audit").args(&args).current_dir(tmp.path()), "");
        assert_eq!(out.code, 2, "{args:?}: {}", out.text());
    }
}
