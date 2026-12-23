mod common;

use common::{hook, run, write, TempDir};
use serde_json::{json, Value};
use std::path::Path;

fn decision(message: Value) -> String {
    decision_in(None, message)
}

/// The decision on `w-1`'s message, with `state` as its state directory.
fn decision_in(state: Option<&Path>, message: Value) -> String {
    let payload =
        json!({"tool_name": "SendMessage", "tool_input": {"to": "lead", "message": message}});
    let mut cmd = hook("message-form");
    cmd.env("AGENT_WORKER", "w-1");
    if let Some(state) = state {
        cmd.env("AGENT_WORK", state);
    }
    let out = run(&mut cmd, &payload.to_string());
    assert_eq!(out.code, 0, "{}", out.text());
    if out.stdout.is_empty() {
        return "allow".to_owned();
    }
    let v: Value = serde_json::from_str(&out.stdout).expect("JSON");
    assert!(v["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap_or_default()
        .contains("Expected <sender> <TYPE>"));
    v["hookSpecificOutput"]["permissionDecision"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn every_type_with_its_keys_passes() {
    for line in [
        "w-1 PLAN path=handoffs/w-1-plan.md",
        "w-1 DRAFTS dir=handoffs/w-1-protected",
        "w-1 VERIFY head=w1x123",
        "w-1 GREEN head=w1x123\nfree text",
        "w-1 GREEN head=w1x123\n",
        "w-1 RED head=w1x123 check=lint",
        "w-1 PUSHED head=w1x123 pr=12",
        "w-1 GRANT id=r7",
        "w-1 APPROVE user=\"yes, workers only\" q=\"approve it?\"",
        "w-1 Q",
        "w-1 INFO",
    ] {
        assert_eq!(decision(json!(line)), "allow", "{line}");
    }
}

#[test]
fn a_line_that_does_not_parse_is_denied_with_the_form() {
    for line in [
        "",
        "Here is my plan",
        "w-1",
        "w-2 GREEN head=w1x",
        "lead GREEN head=w1x",
        "w-1 DONE head=w1x",
        "w-1 GREEN",
        "w-1 RED head=w1x",
        "w-1 GREEN head=",
        "w-1 GREEN head=a b",
        "w-1 GREEN head=\"w1x\"",
        "w-1 APPROVE user=\"unclosed q=x",
        "\nw-1 GREEN head=w1x",
        "w-1 PLAN",
        "w-1 DRAFTS",
        "w-1 GRANT",
        "w-1 WITHDRAW",
        "w-1 WITHDRAW id=r7",
        "w-1 PUSHED head=w1x",
        "w-1 APPROVE user=\"yes\"",
        "w-1 APPROVE q=\"ok?\"",
        "w-1 APPROVE user=\"\" q=\"x\"",
        "w-1 Q why?",
    ] {
        assert_eq!(decision(json!(line)), "deny", "{line:?}");
    }
}

#[test]
fn a_withdrawal_removes_the_senders_own_request_and_no_other() {
    let tmp = TempDir::new("withdraw");
    let [own, other] = ["a", "b"].map(|c| c.repeat(64));
    let file = |id: &str| tmp.path().join(format!("requests/{id}.json"));
    write(&file(&own), "{\"worker\": \"w-1\"}\n");
    write(&file(&other), "{\"worker\": \"w-2\"}\n");
    let withdraw = |id: &str| {
        let line = format!("w-1 WITHDRAW id={id}");
        decision_in(Some(tmp.path()), json!(line))
    };
    assert_eq!(withdraw(&other), "deny");
    assert!(file(&other).is_file());
    assert_eq!(withdraw(&own), "allow");
    assert!(!file(&own).exists());
    // Already closed: a repeated message passes.
    assert_eq!(withdraw(&own), "allow");

    // A record that does not parse names no worker, so no one may remove it.
    write(&file(&own), "not json\n");
    assert_eq!(withdraw(&own), "deny");
    assert!(file(&own).is_file());

    // Ids are taken in order: the sender's own is removed before another's denies the message.
    write(&file(&own), "{\"worker\": \"w-1\"}\n");
    assert_eq!(withdraw(&format!("{own} id={other}")), "deny");
    assert!(!file(&own).exists());
    assert!(file(&other).is_file());
}

#[test]
fn an_id_that_would_leave_the_requests_directory_is_denied() {
    let tmp = TempDir::new("withdraw-path");
    let note = tmp.path().join("note.json");
    write(&note, "{\"worker\": \"w-1\"}\n");
    std::fs::create_dir_all(tmp.path().join("requests")).expect("requests");
    let decision = decision_in(Some(tmp.path()), json!("w-1 WITHDRAW id=../note"));
    assert_eq!(decision, "deny");
    assert!(note.is_file());
}

#[test]
fn a_withdrawal_that_cannot_remove_the_request_is_denied() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new("withdraw-stuck");
    let [stuck, unreadable] = ["a", "b"].map(|c| c.repeat(64));
    let requests = tmp.path().join("requests");
    let file = requests.join(format!("{stuck}.json"));
    write(&file, "{\"worker\": \"w-1\"}\n");
    // A directory in the request's place fails the read with something other than NotFound.
    std::fs::create_dir_all(requests.join(format!("{unreadable}.json"))).expect("block the read");
    let withdraw = |id: &str| {
        let line = format!("w-1 WITHDRAW id={id}");
        decision_in(Some(tmp.path()), json!(line))
    };
    assert_eq!(withdraw(&unreadable), "deny");
    let mode = |bits| std::fs::set_permissions(&requests, std::fs::Permissions::from_mode(bits));
    mode(0o555).expect("lock");
    let decision = withdraw(&stuck);
    mode(0o755).expect("unlock");
    assert_eq!(decision, "deny");
    assert!(file.is_file());
}

#[test]
fn a_withdrawal_with_no_state_directory_is_denied() {
    let tmp = TempDir::new("withdraw-no-state");
    let line = format!("w-1 WITHDRAW id={}", "a".repeat(64));
    let payload = json!({"tool_name": "SendMessage", "tool_input": {"message": line}});
    let mut command = hook("message-form");
    command
        .env("AGENT_WORKER", "w-1")
        .env_remove("AGENT_WORK")
        .env_remove("CLAUDE_PROJECT_DIR")
        .env("HOME", tmp.path())
        .current_dir(tmp.path());
    let out = run(&mut command, &payload.to_string());
    assert!(out.stdout.contains("no state directory"), "{}", out.text());
}

#[test]
fn a_structured_message_is_exempt() {
    assert_eq!(
        decision(json!({"type": "shutdown_response", "request_id": "1", "approve": true})),
        "allow"
    );
}
