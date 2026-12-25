mod common;

use common::{git, run, verdict, write, Lead, TempDir, Verdict, WORKER};
use serde_json::{json, Value};
use std::path::Path;

const PUSH: &str = "git push origin feature/issue-12";

/// Assert the refusal opens with the rule that matched and the segment it matched.
fn assert_names(verdict: &Verdict, rule: &str, segment: &str) {
    let opening = format!("worker-permission: rule: {rule}; segment: {segment}. ");
    assert_eq!(verdict.behavior, "deny");
    assert!(
        verdict.message.starts_with(&opening),
        "want it to open with {opening:?}, got {:?}",
        verdict.message
    );
}

/// Ask about a Bash call made from a fresh checkout of `feature/issue-12`.
fn bash(test: &str, command: &str) -> Verdict {
    let lead = Lead::new(test);
    let repo = lead.repo("repo", "feature/issue-12");
    lead.bash(&repo, command)
}

#[test]
fn a_merge_refusal_names_the_words_that_matched() {
    let verdict = bash("wpr-merge", "ls && gh pr merge 5");
    assert_names(&verdict, "merge, token read or waiver words", "gh pr merge");
}

#[test]
fn an_unlisted_gh_refusal_names_the_command_that_spells_it() {
    let verdict = bash("wpr-gh", "ls src && env gh pr view 5");
    assert_names(
        &verdict,
        "gh in a shape the push gate does not list",
        "env gh pr view 5",
    );
}

#[test]
fn an_unlisted_gh_refusal_of_an_unsplittable_call_names_the_whole_call() {
    let command = "$(which gh) pr view 5 # it's";
    let verdict = bash("wpr-gh-whole", command);
    assert_names(
        &verdict,
        "gh in a shape the push gate does not list",
        command,
    );
}

#[test]
fn a_settings_refusal_names_the_command_that_is_no_known_read() {
    let verdict = bash(
        "wpr-settings",
        "cat .claude/settings.json && rm -f notes.txt",
    );
    assert_names(
        &verdict,
        "a call naming .claude settings or the directory, with a command that is no known read",
        "rm -f notes.txt",
    );
}

#[test]
fn a_settings_refusal_of_an_unreadable_call_names_the_whole_call() {
    let verdict = bash("wpr-heredoc", "cat <<EOF > .claude/settings.json\n{}\nEOF");
    assert_names(
        &verdict,
        "a call naming .claude settings or the directory, with a redirect, heredoc, subshell, open quote, $ or backtick",
        r"cat <<EOF > .claude/settings.json\u000a{}\u000aEOF",
    );
}

#[test]
fn a_session_directory_refusal_names_the_command_run_there() {
    let lead = Lead::new("wpr-cwd");
    let cwd = Path::new("/r/.claude");
    let verdict = lead.bash(cwd, "rm -f notes.txt");
    assert_names(
        &verdict,
        "a command that is no known read, run from inside the .claude directory",
        "rm -f notes.txt",
    );
}

#[test]
fn a_secrets_refusal_names_the_command_that_runs_the_tool() {
    let verdict = bash("wpr-secret", "ls && op read op://vault/item");
    assert_names(&verdict, "a secrets tool", "op read op://vault/item");
}

#[test]
fn a_file_tool_refusal_names_the_path() {
    let lead = Lead::new("wpr-file");
    let input = json!({"file_path": "/r/.claude/settings.json", "content": "{}"});
    let verdict = lead.ask_as(WORKER, lead.tmp.path(), "Write", input);
    assert_names(
        &verdict,
        "a file tool aimed at .claude settings or the directory",
        "/r/.claude/settings.json",
    );
}

#[test]
fn a_push_shape_refusal_names_the_command_that_pushes() {
    let verdict = bash("wpr-push", &format!("git add -A && {PUSH}"));
    assert_names(&verdict, "a push that is not the whole call", PUSH);
}

#[test]
fn a_wrong_branch_refusal_names_the_push() {
    let verdict = bash("wpr-branch", "git push origin feature/issue-5");
    assert_names(
        &verdict,
        "a push of a branch that is not checked out",
        "git push origin feature/issue-5",
    );
}

#[test]
fn a_detached_head_refusal_names_the_push() {
    let lead = Lead::new("wpr-detached");
    let repo = lead.repo("repo", "feature/issue-12");
    git(&repo, &["checkout", "-q", "--detach"]);
    let verdict = lead.bash(&repo, PUSH);
    assert_names(&verdict, "a push with no readable branch at HEAD", PUSH);
}

#[test]
fn an_unsplittable_call_refusal_names_the_call() {
    let verdict = bash("wpr-split", "echo it's");
    assert_names(
        &verdict,
        "a call that cannot be split into words",
        "echo it's",
    );
}

#[test]
fn a_no_checkout_refusal_names_the_call() {
    let lead = Lead::new("wpr-no-checkout");
    let outside = TempDir::new("wpr-no-checkout-outside");
    let verdict = lead.bash(outside.path(), "bash build.sh");
    assert_names(
        &verdict,
        "a Bash call from outside a checkout",
        "bash build.sh",
    );
}

#[test]
fn a_grant_route_refusal_says_no_standing_allow_matched() {
    let verdict = bash("wpr-grant", "cargo publish");
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
    let opening = "worker-permission: rule: no standing allow (a gh issue call naming the repository with -R, to read any issue there, or to comment on or edit the own with an inline body; a lone push of the own branch; known reads; a status line in the own handoff): this call needs the user's go";
    assert!(verdict.message.starts_with(opening), "{}", verdict.message);
}

/// Assert the refusal of a rule that matched no text of the call opens with that rule.
fn assert_names_only(verdict: &Verdict, rule: &str) {
    let opening = format!("worker-permission: rule: {rule}. ");
    assert_eq!(verdict.behavior, "deny");
    assert!(verdict.message.starts_with(&opening), "{}", verdict.message);
}

#[test]
fn a_worker_name_refusal_names_its_rule() {
    let lead = Lead::new("wpr-name");
    let verdict = lead.ask_as("lead", lead.tmp.path(), "Read", json!({}));
    assert_names_only(&verdict, "worker name");
}

#[test]
fn a_request_payload_refusal_names_its_rule() {
    let lead = Lead::new("wpr-payload");
    let verdict = verdict(&run(&mut lead.hook(WORKER), "{not json"));
    assert_names_only(&verdict, "request payload");
}

#[test]
fn a_request_record_refusal_names_its_rule() {
    let lead = Lead::new("wpr-record");
    write(&lead.state(), "a file where the directory should be\n");
    let verdict = lead.bash(lead.tmp.path(), "cargo publish");
    assert_names_only(&verdict, "request record");
}

#[test]
fn a_state_directory_refusal_names_its_rule() {
    let lead = Lead::new("wpr-no-state");
    let mut hook = lead.hook(WORKER);
    hook.env_remove("AGENT_WORK");
    let input = json!({"tool_name": "Read", "tool_input": {}, "cwd": lead.tmp.path()});
    let verdict = verdict(&run(&mut hook, &input.to_string()));
    assert_names_only(&verdict, "state directory");
}

#[test]
fn a_named_segment_is_cut_to_200_characters_from_both_ends() {
    let long = format!("op read {}end", "a".repeat(400));
    let verdict = bash("wpr-long", &long);
    let segment = format!("op read {}...{}end", "a".repeat(90), "a".repeat(96));
    assert_names(&verdict, "a secrets tool", &segment);
}

#[test]
fn a_segment_of_200_characters_is_kept_whole() {
    let command = format!("op read {}", "a".repeat(192));
    let verdict = bash("wpr-200", &command);
    assert_names(&verdict, "a secrets tool", &command);
}

#[test]
fn a_segment_of_201_characters_is_cut() {
    let verdict = bash("wpr-201", &format!("op read {}", "a".repeat(193)));
    let segment = format!("op read {}...{}", "a".repeat(90), "a".repeat(99));
    assert_names(&verdict, "a secrets tool", &segment);
}

#[test]
fn an_escape_across_the_head_cut_is_left_out_whole() {
    let command = format!("op read {}\u{202e}{}", "a".repeat(88), "a".repeat(200));
    let verdict = bash("wpr-cut-head", &command);
    let segment = format!("op read {}...{}", "a".repeat(88), "a".repeat(99));
    assert_names(&verdict, "a secrets tool", &segment);
}

#[test]
fn an_escape_across_the_tail_cut_is_left_out_whole() {
    let command = format!("op read {}\u{202e}{}", "a".repeat(200), "a".repeat(95));
    let verdict = bash("wpr-cut-tail", &command);
    let segment = format!("op read {}...{}", "a".repeat(90), "a".repeat(95));
    assert_names(&verdict, "a secrets tool", &segment);
}

#[test]
fn escapes_that_end_and_start_at_the_cuts_are_kept() {
    let command = format!(
        "op read {}\u{202e}{}\u{202e}{}",
        "a".repeat(84),
        "a".repeat(200),
        "a".repeat(93)
    );
    let verdict = bash("wpr-cut-kept", &command);
    let escape = concat!('\\', "u202e");
    let segment = format!(
        "op read {}{escape}...{escape}{}",
        "a".repeat(84),
        "a".repeat(93)
    );
    assert_names(&verdict, "a secrets tool", &segment);
}

/// Ask about `command` with the fields of `extra` added to the payload.
fn ask_with(lead: &Lead, cwd: &Path, command: &str, extra: &Value) -> Verdict {
    let mut payload = json!({"tool_name": "Bash", "tool_input": {"command": command}, "cwd": cwd});
    for (key, value) in extra.as_object().unwrap() {
        payload[key] = value.clone();
    }
    let mut hook = lead.hook(WORKER);
    hook.env("CLAUDE_PROJECT_DIR", cwd);
    verdict(&run(&mut hook, &payload.to_string()))
}

fn subagent() -> Value {
    json!({"agent_id": "a-made-up-agent", "agent_type": "general-purpose"})
}

const REPORT_BACK: &str = "report the refused call back to the session that started you.";

#[test]
fn a_subagents_refusal_records_no_request_and_says_to_report_back() {
    let lead = Lead::new("wpr-subagent");
    let repo = lead.repo("repo", "feature/issue-12");
    let verdict = ask_with(&lead, &repo, "cargo publish", &subagent());
    assert_eq!(verdict.behavior, "deny");
    for words in [
        "rule: no standing allow (",
        "known reads",
        "a subagent's call has no grant route",
        REPORT_BACK,
    ] {
        assert!(verdict.message.contains(words), "{}", verdict.message);
    }
    assert!(!lead.state().join("requests").exists());
    assert!(!lead.state().join("lead-inbox.txt").exists());
}

#[test]
fn a_subagents_call_spends_no_grant_which_the_main_session_then_takes() {
    let lead = Lead::new("wpr-subagent-grant");
    let repo = lead.repo("repo", "feature/issue-12");
    // `agent_type` alone is the main thread of a session started with `--agent`.
    let main = json!({"agent_type": "general-purpose"});
    let id = ask_with(&lead, &repo, "cargo publish", &main)
        .id()
        .to_owned();
    let request = lead.state().join("requests").join(format!("{id}.json"));
    assert!(request.exists());
    let grant = lead.state().join("grants").join(&id);
    write(&grant, &format!("{WORKER}\n"));
    let refused = ask_with(&lead, &repo, "cargo publish", &subagent());
    assert_eq!(refused.behavior, "deny");
    assert!(grant.exists());
    let granted = ask_with(&lead, &repo, "cargo publish", &main);
    assert_eq!(granted.behavior, "allow");
}

#[test]
fn a_subagents_mcp_refusal_does_not_say_to_hand_the_request_over() {
    let lead = Lead::new("wpr-subagent-mcp");
    let repo = lead.repo("repo", "feature/issue-12");
    let tool = "mcp__tracker__merge_pull_request";
    let mut extra = subagent();
    extra["tool_name"] = tool.into();
    let refused = ask_with(&lead, &repo, "", &extra);
    assert_eq!(refused.behavior, "deny");
    assert!(
        refused.message.ends_with(REPORT_BACK),
        "{}",
        refused.message
    );
    let hand_over = "Give the lead the exact request";
    assert!(!refused.message.contains(hand_over), "{}", refused.message);
    let main = lead.ask_as(WORKER, &repo, tool, json!({}));
    assert!(main.message.contains(hand_over), "{}", main.message);
}

#[test]
fn a_subagent_keeps_the_standing_allows_and_the_refusals_with_no_grant_route() {
    let lead = Lead::new("wpr-subagent-rules");
    let repo = lead.repo("repo", "feature/issue-12");
    let read = ask_with(&lead, &repo, "ls", &subagent());
    assert_eq!(read.behavior, "allow");
    let refused = ask_with(&lead, &repo, "op read op://vault/item", &subagent());
    assert_names(&refused, "a secrets tool", "op read op://vault/item");
    assert!(
        refused.message.ends_with(REPORT_BACK),
        "{}",
        refused.message
    );
    let hand_over = "Give the lead the exact command";
    assert!(!refused.message.contains(hand_over), "{}", refused.message);
    let main = lead.bash(&repo, "op read op://vault/item");
    assert!(!main.message.contains("subagent"), "{}", main.message);
    assert!(main.message.contains(hand_over), "{}", main.message);
}

#[test]
fn a_call_that_only_mentions_gh_is_not_refused_for_its_shape() {
    let lead = Lead::new("wpr-gh-mention");
    let repo = lead.repo("repo", "feature/issue-12");
    lead.assert_no_grant_route(&repo, &["git commit -m 'gh pr merge 5'"], "no grant route");
    let read = ask_with(&lead, &repo, "grep -n 'gh in a shape' notes", &json!({}));
    assert_eq!(read.behavior, "allow", "{}", read.message);
    let commit = ask_with(&lead, &repo, "git commit -m 'fix: gh shapes'", &json!({}));
    assert!(!commit.id().is_empty(), "{}", commit.message);
}

#[test]
fn a_named_segment_reaches_the_worker_escaped() {
    let verdict = bash("wpr-bidi", "op read \u{202e}x");
    let escaped = concat!("op read ", '\\', "u202ex");
    assert_names(&verdict, "a secrets tool", escaped);
}
