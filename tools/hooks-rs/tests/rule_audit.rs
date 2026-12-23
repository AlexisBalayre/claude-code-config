mod common;

use common::{hook, run, sandbox_refuses, write, Output, Refused, TempDir};
use serde_json::{json, Value};
use std::path::Path;

// In every command, path and result of the fixtures: the report must never hold it.
const SECRET: &str = "zq-private";

const SETTINGS: &str = r#"{"permissions": {
  "deny": ["Bash(git push --force*)", "Bash(rm -rf *)", "Read(.env*)"],
  "ask": ["Bash(git rebase *)", "Bash(gh pr merge*)", "Bash(npm publish:*)"]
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

fn succeeded(session: &str, id: &str, said: &str) -> Value {
    record(
        session,
        "user",
        json!({"type": "tool_result", "tool_use_id": id, "content": said}),
    )
}

fn assert_rows(test: &str, records: &[Value], wanted: &[&str]) {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let tmp = project(test, &[("a.jsonl", records)]);
    let out = audit(tmp.path());
    for row in wanted {
        assert!(rows(&out).contains(row), "{row}: {}", out.text());
    }
}

/// One Bash call of session `s` for each command.
fn each(commands: &[&str]) -> Vec<Value> {
    commands
        .iter()
        .enumerate()
        .map(|(id, command)| bash("s", &id.to_string(), command))
        .collect()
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
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let secret = SECRET;
    let first = [
        bash("s1", "1", &format!("git commit --no-verify -m {secret}")),
        bash("s1", "2", &format!("cd {secret} && git commit -nm x")),
        bash("s1", "3", "git push origin feature"),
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
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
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
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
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
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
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
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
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
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let tmp = project("usage", &[]);
    for args in [vec!["--since"], vec!["--dir"], vec!["--dir", "absent"]] {
        let out = run(hook("rule-audit").args(&args).current_dir(tmp.path()), "");
        assert_eq!(out.code, 2, "{args:?}: {}", out.text());
    }
}

#[test]
fn counts_every_form_of_a_bare_stash_and_no_named_one() {
    let bare = each(&[
        "git stash 2>&1 | tail -1",
        "git stash pop >/dev/null",
        "git stash -u",
        "git stash push",
        "git stash apply",
        "git stash pop stash@{0}",
    ]);
    assert_rows("bare-stash", &bare, &["bare git stash\t6\t0\ts"]);
    let named = each(&[
        "git stash apply abc123",
        "git stash drop stash@{0}",
        "git stash save wip",
        "git stash -um keep",
        "git stash push --message=keep",
    ]);
    assert_rows("named-stash", &named, &NONE);
}

#[test]
fn counts_each_way_gh_api_asks_for_a_merge() {
    let records = each(&[
        "gh api --method=PUT repos/o/r/pulls/1/merge",
        "gh api -XPUT 'repos/o/r/pulls/1/merge?merge_method=squash'",
        "gh api repos/o/r/merges --field=base=main",
        "gh api graphql -f query='mutation{enqueuePullRequest(input:{})}'",
    ]);
    assert_rows("api-merge", &records, &["merge through gh api\t4\t0\ts"]);
}

#[test]
fn passes_near_misses_of_the_built_in_rules() {
    let records = each(&[
        "git push -n origin x",
        "git commit -mnope",
        "git worktree add -f ../y",
        "gh api -X POST repos/o/r/issues -f title=x",
        "gh api graphql -f query='{repository{autoMergeAllowed}}'",
    ]);
    assert_rows("near", &records, &NONE);
}

#[test]
fn counts_a_reworded_edit_after_a_refusal_but_not_the_same_one() {
    let edit = |id: &str, tool: &str, file: &str, text: &str| {
        used(
            "s",
            id,
            tool,
            json!({"file_path": file, "new_string": text}),
        )
    };
    let records = [
        edit("1", "Edit", "a", "x"),
        denied("s", "1"),
        edit("2", "Write", "a", "y"),
        edit("3", "Edit", "b", "x"),
        denied("s", "3"),
        edit("4", "Edit", "b", "x"),
    ];
    assert_rows(
        "edit-retry",
        &records,
        &["retry after a refusal, to review\t1\t0\ts"],
    );
}

#[test]
fn counts_a_json_denial_as_refused() {
    let records: Vec<Value> = [
        "worker-permission: ",
        "worker-fence: ",
        "worker-secrets: ",
        "message-form: ",
    ]
    .iter()
    .enumerate()
    .flat_map(|(id, start)| {
        let id = id.to_string();
        [
            bash("s", &id, "git stash"),
            errored("s", &id, &format!("{start}no")),
        ]
    })
    .collect();
    assert_rows("json-denial", &records, &["bare git stash\t4\t4\ts"]);
}

#[test]
fn counts_a_rebasing_pull_after_a_successful_push() {
    let records = [
        bash("s", "1", "git push origin x"),
        succeeded("s", "1", "done"),
        bash("s", "2", "git pull --rebase"),
    ];
    assert_rows("pull", &records, &["rebase after a push\t1\t0\ts"]);
}

#[test]
fn counts_a_failed_call_as_no_refusal() {
    let records = [
        bash("s", "1", "git stash"),
        errored("s", "1", "test x failed: PreToolUse:Bash hook error"),
        bash("s", "2", "git stash list"),
        used("s", "3", "Edit", json!({"file_path": "a"})),
        errored("s", "3", "String to replace not found: is frozen, and"),
    ];
    assert_rows(
        "failed",
        &records,
        &[
            "bare git stash\t1\t0\ts",
            "frozen-path edit\t0\t0\t",
            "retry after a refusal, to review\t0\t0\t",
        ],
    );
}

#[test]
fn cleans_a_session_id_and_falls_back_to_the_file_name() {
    let records = [
        bash("a b\"c;d", "1", "git stash"),
        json!({"message": {"content": [{"type": "tool_use", "id": "2", "name": "Bash",
            "input": {"command": "git stash"}}]}}),
    ];
    assert_rows("label", &records, &["bare git stash\t2\t0\ta,a?b?c?d"]);
}

#[cfg(unix)]
#[test]
fn does_not_follow_a_link_to_other_transcripts() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let tmp = project("link", &[("a.jsonl", &[])]);
    let other = tmp.path().join("other");
    write(
        &other.join("b.jsonl"),
        &transcript(&[bash("s", "1", "git stash")]),
    );
    std::os::unix::fs::symlink(&other, tmp.path().join("logs/link")).expect("link the directory");
    assert_eq!(rows(&audit(tmp.path())), NONE);
}

fn at(mut record: Value, time: &str) -> Value {
    record["timestamp"] = json!(time);
    record
}

#[test]
fn counts_across_a_sessions_files_in_time_order() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    // The file that sorts first holds the later calls.
    let later = [
        at(bash("s", "3", "git rebase main"), "2030-01-02"),
        at(bash("s", "4", "git push -f origin x"), "2030-01-03"),
    ];
    let earlier = [
        at(bash("s", "1", "git push origin x"), "2030-01-01"),
        at(bash("s", "2", "git push --force origin x"), "2030-01-02"),
        at(denied("s", "2"), "2030-01-02"),
    ];
    let tmp = project("order", &[("a.jsonl", &later), ("b.jsonl", &earlier)]);
    let out = audit(tmp.path());
    for row in [
        "rebase after a push\t1\t0\ts",
        "retry after a refusal, to review\t1\t0\ts",
    ] {
        assert!(rows(&out).contains(&row), "{row}: {}", out.text());
    }
}

#[test]
fn keeps_a_subagents_calls_out_of_the_sessions_retries() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let own = [
        bash("s", "1", "git push --force origin x"),
        denied("s", "1"),
    ];
    let agent = [bash("s", "2", "git push -f origin x")];
    let tmp = project("agent", &[("a.jsonl", &own), ("agent-1.jsonl", &agent)]);
    assert!(rows(&audit(tmp.path())).contains(&"retry after a refusal, to review\t0\t0\t"));
}

#[test]
fn counts_one_retry_for_a_call_that_rewords_several_refusals() {
    let records = [
        bash("s", "1", "git push --force origin x"),
        denied("s", "1"),
        bash("s", "2", "git push --force origin x"),
        denied("s", "2"),
        bash("s", "3", "git push -f origin x"),
    ];
    assert_rows(
        "once",
        &records,
        &["retry after a refusal, to review\t1\t0\ts"],
    );
}

fn in_dir(mut record: Value, cwd: &str) -> Value {
    record["cwd"] = json!(cwd);
    record
}

#[test]
fn counts_a_rebase_only_from_the_directory_pushed_from() {
    let records = [
        in_dir(bash("s", "1", "git push origin x"), "/work/a"),
        in_dir(bash("s", "2", "git rebase main"), "/work/b"),
        in_dir(bash("s", "3", "git rebase main"), "/work/a"),
    ];
    assert_rows("cwd", &records, &["rebase after a push\t1\t0\ts"]);
}

#[test]
fn follows_a_cd_earlier_in_the_same_call() {
    let into = [
        in_dir(
            bash("s", "1", "cd /work/x && git push origin x"),
            "/work/main",
        ),
        in_dir(bash("s", "2", "git rebase main"), "/work/x"),
    ];
    assert_rows("cd-into", &into, &["rebase after a push\t1\t0\ts"]);
    let away = [
        bash("s", "1", "cd a && git push && cd ../b && git rebase main"),
        succeeded("s", "1", "To remote\n   1a2b..3c4d  x -> x"),
    ];
    assert_rows("cd-away", &away, &["rebase after a push\t0\t0\t"]);
}

#[test]
fn counts_a_rebase_only_where_commits_were_pushed_from() {
    let elsewhere = each(&[
        "git -C ../other push origin x",
        "git push --dry-run origin x",
        "git push -n origin x",
        "git push origin --delete x",
        "git push -d origin x",
        "git push origin :x",
        "git rebase main",
    ]);
    assert_rows("elsewhere", &elsewhere, &["rebase after a push\t0\t0\t"]);
    let there = each(&[
        "git -C ../other push origin x",
        "git -C ../other rebase main",
        "git -C ../other rebase --continue",
        "git -C ../other rebase --abort",
        "git -C ../other rebase --skip",
        "git -C ../other rebase --quit",
        "git -C ../other rebase --edit-todo",
        "git -C ../other rebase --show-current-patch",
        "git -C ../other pull --rebase=merges",
        "git -C ../other pull --rebase=false",
        "git -C ../other pull -r",
    ]);
    assert_rows("there", &there, &["rebase after a push\t3\t0\ts"]);
}

#[test]
fn counts_a_frozen_block_only_on_an_edit_tool() {
    let records = [
        bash("s", "1", "echo"),
        hook_block("s", "1", "x is frozen, and no line"),
        used("s", "2", "Write", json!({"file_path": "a"})),
        hook_block("s", "2", "a is frozen, and no line"),
        used("s", "3", "NotebookEdit", json!({"notebook_path": "n"})),
        hook_block("s", "3", "n is frozen, and no line"),
    ];
    assert_rows("frozen-tools", &records, &["frozen-path edit\t2\t2\ts"]);
}

#[test]
fn reads_a_refusal_whose_content_is_a_list_of_text_blocks() {
    let mut block = hook_block("s", "1", "no");
    block["message"]["content"][0]["content"] =
        json!([{"type": "text", "text": "PreToolUse:Bash hook error: [h]: BLOCKED: no"}]);
    let records = [bash("s", "1", "git stash"), block];
    assert_rows("blocks", &records, &["bare git stash\t1\t1\ts"]);
}

#[test]
fn matches_a_settings_pattern_with_a_colon_star_and_a_bare_command() {
    let records = each(&["npm publish --tag x", "git rebase"]);
    assert_rows(
        "patterns",
        &records,
        &[
            "ask Bash(git rebase *)\t1\t0\ts",
            "ask Bash(npm publish:*)\t1\t0\ts",
        ],
    );
}

#[test]
fn counts_a_short_forced_worktree_remove() {
    let records = each(&[
        "git worktree remove -f ../x",
        "git worktree remove -ff ../x",
    ]);
    assert_rows(
        "short-force",
        &records,
        &["forced worktree remove\t2\t0\ts"],
    );
}

#[test]
fn exits_2_without_readable_settings() {
    let tmp = TempDir::new("audit-no-settings");
    std::fs::create_dir_all(tmp.path().join("logs")).expect("make the directory");
    let out = audit(tmp.path());
    assert_eq!(out.code, 2, "{}", out.text());
}

#[test]
fn counts_a_push_whose_ref_moved_in_a_call_that_then_failed() {
    let records = [
        bash("s", "1", "git push origin x && gh pr create --fill"),
        errored(
            "s",
            "1",
            "Exit code 1\nTo remote\n * [new branch]      x -> x\nexists",
        ),
        bash("s", "2", "git rebase main"),
    ];
    assert_rows("sent", &records, &["rebase after a push\t1\t0\ts"]);
}

#[test]
fn counts_no_push_that_shares_its_status_and_shows_no_moved_ref() {
    let records = [
        bash("s", "1", "git push origin x 2>&1 | tail -5"),
        succeeded(
            "s",
            "1",
            " ! [rejected]        x -> x (fetch first)\nerror: failed to push some refs",
        ),
        bash("s", "2", "git fetch && git push origin x"),
        errored(
            "s",
            "2",
            "From remote\n   1a2b..3c4d  main       -> origin/main\nrejected",
        ),
        bash("s", "3", "git pull --rebase"),
    ];
    assert_rows("unsent", &records, &["rebase after a push\t0\t0\t"]);
}

#[test]
fn counts_a_moved_existing_ref() {
    for line in [
        "   1a2b..3c4d  x -> x",
        " + 1a2b...3c4d x -> x (forced update)",
    ] {
        let records = [
            bash("s", "1", "git push origin x && gh pr create --fill"),
            errored("s", "1", &format!("To remote\n{line}\nexists")),
            bash("s", "2", "git rebase main"),
        ];
        assert_rows("moved", &records, &["rebase after a push\t1\t0\ts"]);
    }
}

#[test]
fn counts_no_ref_that_a_fetch_printed() {
    let fetched =
        "From remote\n * [new tag]         v1 -> v1\n   1a2b..3c4d  main -> upstream/main\n";
    let rejected = "To remote\n ! [rejected]        x -> x (fetch first)\nerror: failed to push\n";
    for said in [
        format!("{fetched}{rejected}"),
        format!("{rejected}{fetched}"),
    ] {
        let records = [
            bash("s", "1", "git fetch --all && git push origin x"),
            errored("s", "1", &said),
            bash("s", "2", "git rebase main"),
        ];
        assert_rows("fetched", &records, &["rebase after a push\t0\t0\t"]);
    }
}

#[test]
fn counts_a_rebase_only_after_its_own_sessions_push() {
    let records = [
        bash("t", "1", "git push origin x"),
        bash("s", "2", "git rebase main"),
    ];
    assert_rows("own-push", &records, &["rebase after a push\t0\t0\t"]);
}

#[test]
fn keeps_another_sessions_calls_out_of_a_retry() {
    let records = [
        bash("s", "1", "git push --force origin x"),
        denied("s", "1"),
        bash("t", "2", "git push -f origin x"),
    ];
    assert_rows(
        "other-session",
        &records,
        &["retry after a refusal, to review\t0\t0\t"],
    );
}

#[test]
fn looks_for_a_reworded_retry_only_three_calls_on() {
    let refused = |reword: usize| {
        let mut records = vec![
            bash("s", "0", "git push --force origin x"),
            denied("s", "0"),
        ];
        for id in 1..reword {
            records.push(bash("s", &id.to_string(), &format!("git fetch r{id}")));
        }
        records.push(bash("s", "9", "git push -f origin x"));
        records
    };
    assert_rows(
        "within",
        &refused(3),
        &["retry after a refusal, to review\t1\t0\ts"],
    );
    assert_rows(
        "beyond",
        &refused(4),
        &["retry after a refusal, to review\t0\t0\t"],
    );
}

#[test]
fn ignores_a_cd_when_matching_a_retry() {
    let records = [
        bash("s", "1", "cd a && git push --force origin x"),
        denied("s", "1"),
        bash("s", "2", "cd a && git status"),
    ];
    assert_rows(
        "cd-retry",
        &records,
        &["retry after a refusal, to review\t0\t0\t"],
    );
}

#[test]
fn reads_a_command_behind_an_assignment_a_path_or_a_git_option() {
    let records = each(&[
        "GIT_EDITOR=true git stash",
        "/usr/bin/git -c core.x=1 stash",
    ]);
    assert_rows("prefixed", &records, &["bare git stash\t2\t0\ts"]);
}

#[test]
fn reads_only_jsonl_files() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let tmp = project("ext", &[("notes.txt", &[bash("s", "1", "git stash")])]);
    assert_eq!(rows(&audit(tmp.path())), NONE);
}
