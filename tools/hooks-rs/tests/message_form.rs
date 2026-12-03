mod common;

use common::{hook, run};
use serde_json::{json, Value};

fn decision(message: Value) -> String {
    let payload =
        json!({"tool_name": "SendMessage", "tool_input": {"to": "lead", "message": message}});
    let mut cmd = hook("message-form");
    cmd.env("AGENT_WORKER", "w-1");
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
        "w-1 VERIFY head=abc123",
        "w-1 GREEN head=abc123\nfree text",
        "w-1 GREEN head=abc123\n",
        "w-1 RED head=abc123 check=lint",
        "w-1 PUSHED head=abc123 pr=12",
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
        "w-2 GREEN head=abc",
        "lead GREEN head=abc",
        "w-1 DONE head=abc",
        "w-1 GREEN",
        "w-1 RED head=abc",
        "w-1 GREEN head=",
        "w-1 GREEN head=a b",
        "w-1 GREEN head=\"abc\"",
        "w-1 APPROVE user=\"unclosed q=x",
        "\nw-1 GREEN head=abc",
        "w-1 PLAN",
        "w-1 DRAFTS",
        "w-1 GRANT",
        "w-1 PUSHED head=abc",
        "w-1 APPROVE user=\"yes\"",
        "w-1 APPROVE q=\"ok?\"",
        "w-1 APPROVE user=\"\" q=\"x\"",
        "w-1 Q why?",
    ] {
        assert_eq!(decision(json!(line)), "deny", "{line:?}");
    }
}

#[test]
fn a_structured_message_is_exempt() {
    assert_eq!(
        decision(json!({"type": "shutdown_response", "request_id": "1", "approve": true})),
        "allow"
    );
}
