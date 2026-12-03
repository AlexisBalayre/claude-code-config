mod common;

use common::{hook, run};
use serde_json::{json, Value};

/// The decision of `worker-secrets` on a Bash call: "deny", or "none" when it says nothing.
fn decision(command: &str) -> String {
    let payload = json!({"cwd": "/", "tool_name": "Bash", "tool_input": {"command": command}});
    let out = run(&mut hook("worker-secrets"), &payload.to_string());
    assert_eq!(out.code, 0, "{}", out.text());
    if out.stdout.is_empty() {
        return "none".to_owned();
    }
    let output: Value = serde_json::from_str(&out.stdout).expect("the decision is JSON");
    assert_eq!(output["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    output["hookSpecificOutput"]["permissionDecision"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn a_secrets_tool_in_another_letter_case_is_denied() {
    for command in [
        "SECURITY help",
        "Security help",
        "/usr/bin/SECURITY help",
        "AWS ssm help",
    ] {
        assert_eq!(decision(command), "deny", "{command}");
    }
}

#[test]
fn a_secrets_tool_behind_a_package_runner_is_denied() {
    for command in [
        "pnpm exec security help",
        "npx security help",
        "yarn dlx op read x",
        "FOO=1 SECURITY help",
        "ls && pnpm exec SECURITY help",
    ] {
        assert_eq!(decision(command), "deny", "{command}");
    }
}

#[test]
fn a_secrets_tool_in_a_call_the_parser_refuses_is_denied() {
    for command in [
        "SECURITY help > out.txt",
        "X=$(SECURITY help)",
        "(SECURITY help)",
        "pnpm exec security help < /dev/null",
        "SECURITY help \"",
        "cat <<EOF\nx\nEOF\nSECURITY help",
        "aws SSM_x > o; AWS secretsmanager list-secrets > o",
    ] {
        assert_eq!(decision(command), "deny", "{command}");
    }
}

#[test]
fn a_call_the_parser_refuses_that_names_no_secrets_tool_is_left_alone() {
    for command in [
        "echo hi > out.txt",
        "git status 2> err",
        "ls $(pwd)",
        "aws s3 ls > o",
    ] {
        assert_eq!(decision(command), "none", "{command}");
    }
}

#[test]
fn a_call_that_only_names_a_secrets_tool_is_left_alone() {
    for command in [
        "git status",
        "echo security",
        "git commit -m 'SECURITY fix'",
        "pnpm test",
    ] {
        assert_eq!(decision(command), "none", "{command}");
    }
}

#[test]
fn a_call_that_is_no_bash_call_is_left_alone() {
    let payload = json!({"cwd": "/", "tool_name": "Read", "tool_input": {"file_path": "SECURITY"}});
    let out = run(&mut hook("worker-secrets"), &payload.to_string());
    assert_eq!((out.code, out.stdout.as_str()), (0, ""));
}
