mod common;

use common::{git, run, verdict, write, Lead, Verdict, WORKER};
use serde_json::{json, Value};
use std::path::PathBuf;

const TOOL: &str = "mcp__tracker__update_issue";

/// Hold the checkout of the worker on issue 12, whose project names the keys a write may carry.
struct Ticket {
    lead: Lead,
    repo: PathBuf,
}

impl Ticket {
    fn new(test: &str, keys: Option<&str>) -> Ticket {
        let lead = Lead::new(test);
        let repo = lead.repo("repo", "feature/issue-12");
        if let Some(keys) = keys {
            write(
                &repo.join(".claude/project.env"),
                &format!("WORKER_TRACKER_OWN_KEYS=\"{keys}\"\n"),
            );
        }
        Ticket { lead, repo }
    }

    fn ask(&self, tool: &str, input: Value) -> Verdict {
        let payload = json!({"cwd": &self.repo, "tool_name": tool, "tool_input": input});
        let mut hook = self.lead.hook(WORKER);
        hook.env("AGENT_GH_REPO", "o/repo").current_dir(&self.repo);
        verdict(&run(&mut hook, &payload.to_string()))
    }

    fn assert_grant_route(&self, tool: &str, input: Value) {
        let verdict = self.ask(tool, input.clone());
        assert!(
            !verdict.id().is_empty(),
            "{tool} {input}: {}",
            verdict.message
        );
    }
}

const READ: &str = "mcp__tracker__get_issue";

/// A project whose tracker ids are `T-<n>`, with one write tool and one read tool.
fn prefixed(test: &str, lines: &str) -> Ticket {
    let ticket = Ticket::new(test, None);
    write(&ticket.repo.join(".claude/project.env"), lines);
    ticket
}

const PREFIXED: &str = r#"WORKER_TRACKER_TOOL="mcp__tracker__update_issue"
WORKER_TRACKER_ID_PREFIX="T-"
WORKER_TRACKER_OWN_KEYS="id body"
WORKER_TRACKER_READ_TOOLS="mcp__tracker__get_issue mcp__tracker__list_comments"
WORKER_TRACKER_READ_KEYS="fields limit"
"#;

#[test]
fn a_prefixed_id_names_the_workers_own_ticket_for_the_write_tool_alone() {
    let ticket = prefixed("wpt-prefixed", PREFIXED);
    let verdict = ticket.ask(TOOL, json!({"id": "T-12", "body": "done"}));
    assert_eq!(verdict.behavior, "allow", "{}", verdict.message);
    for input in [
        json!({"id": "T-13", "body": "x"}),
        json!({"id": "T-112"}),
        json!({"id": "XT-12"}),
        json!({"id": "12"}),
        json!({"id": 12}),
        json!({"id": "T-12", "state": "closed"}),
        // A read key is no write key.
        json!({"id": "T-12", "fields": "title"}),
        json!({"body": "T-12"}),
    ] {
        ticket.assert_grant_route(TOOL, input);
    }
    ticket.assert_grant_route("mcp__tracker__delete_issue", json!({"id": "T-12"}));
}

#[test]
fn a_read_tool_reads_the_workers_own_ticket_with_the_read_keys_alone() {
    let ticket = prefixed("wpt-read", PREFIXED);
    for (tool, input) in [
        (READ, json!({"id": "T-12"})),
        (READ, json!({"id": "T-12", "fields": ["title"], "limit": 5})),
        ("mcp__tracker__list_comments", json!({"id": "T-12"})),
    ] {
        let verdict = ticket.ask(tool, input.clone());
        assert_eq!(
            verdict.behavior, "allow",
            "{tool} {input}: {}",
            verdict.message
        );
    }
    for input in [
        json!({"id": "T-13"}),
        json!({"id": "12"}),
        json!({"limit": 5}),
        json!({}),
        // A write key is no read key.
        json!({"id": "T-12", "body": "x"}),
        json!({"id": "T-12", "project": "other"}),
        json!({"id": "T-12", "owner": "x"}),
        json!({"id": "T-12", "dangerouslyDisableSandbox": true}),
    ] {
        ticket.assert_grant_route(READ, input);
    }
    ticket.assert_grant_route("mcp__other__get_issue", json!({"id": "T-12"}));
}

#[test]
fn a_set_tool_keeps_reads_and_writes_in_the_workers_own_repository() {
    let lines = PREFIXED
        .replace("\"fields limit\"", "\"owner repo\"")
        .replace("\"id body\"", "\"id body owner\"");
    let ticket = prefixed("wpt-prefixed-repo", &lines);
    for (tool, input) in [
        (READ, json!({"id": "T-12", "owner": "o", "repo": "repo"})),
        (TOOL, json!({"id": "T-12", "owner": "o"})),
    ] {
        let verdict = ticket.ask(tool, input.clone());
        assert_eq!(
            verdict.behavior, "allow",
            "{tool} {input}: {}",
            verdict.message
        );
    }
    ticket.assert_grant_route(READ, json!({"id": "T-12", "owner": "x", "repo": "repo"}));
    ticket.assert_grant_route(READ, json!({"id": "T-12", "owner": "o", "repo": "other"}));
    ticket.assert_grant_route(TOOL, json!({"id": "T-12", "owner": "x"}));
}

#[test]
fn with_no_write_tool_the_bare_number_rule_stays_and_no_tool_reads() {
    let ticket = prefixed(
        "wpt-no-tool",
        &PREFIXED.replace("\"mcp__tracker__update_issue\"", "\"\""),
    );
    let verdict = ticket.ask(TOOL, json!({"id": "12", "body": "done"}));
    assert_eq!(verdict.behavior, "allow", "{}", verdict.message);
    ticket.assert_grant_route(TOOL, json!({"id": "T-12", "body": "done"}));
    ticket.assert_grant_route(READ, json!({"id": "T-12"}));
    ticket.assert_grant_route(READ, json!({"id": "12", "fields": "title"}));
}

#[test]
fn with_no_prefix_a_set_tool_takes_the_number_and_without_own_keys_nothing_passes() {
    let ticket = prefixed("wpt-no-prefix", &PREFIXED.replace("\"T-\"", "\"\""));
    let verdict = ticket.ask(TOOL, json!({"id": 12}));
    assert_eq!(verdict.behavior, "allow", "{}", verdict.message);
    let ticket = prefixed("wpt-no-own-keys", &PREFIXED.replace("\"id body\"", "\"\""));
    ticket.assert_grant_route(TOOL, json!({"id": "T-12"}));
    ticket.assert_grant_route(READ, json!({"id": "T-12"}));
}

#[test]
fn a_set_tool_takes_the_github_issue_of_the_same_number_out_of_the_workers_writes() {
    let ticket = prefixed("wpt-github-write", PREFIXED);
    for command in [
        "gh issue comment 12 -R o/repo --body 'done'",
        "gh issue edit 12 -R o/repo --body 'done'",
    ] {
        ticket.assert_grant_route("Bash", json!({"command": command}));
    }
    let verdict = ticket.ask(
        "Bash",
        json!({"command": "gh issue view 12 -R o/repo --comments"}),
    );
    assert_eq!(verdict.behavior, "allow", "{}", verdict.message);
}

#[test]
fn the_keys_come_from_the_main_checkout_not_the_worktrees_copy() {
    let input = json!({"id": "12", "state": "closed"});
    for (test, main, tree, allowed) in [
        ("wpt-main-lists", "id state", "id", true),
        ("wpt-tree-lists", "id", "id state", false),
    ] {
        let ticket = Ticket::new(test, Some(main));
        // The worker's branch in a linked worktree, as a launch leaves it.
        let worktree = ticket.lead.tmp.path().join("tree");
        let path = worktree.display().to_string();
        git(&ticket.repo, &["checkout", "-q", "-b", "trunk"]);
        git(
            &ticket.repo,
            &["worktree", "add", "-q", &path, "feature/issue-12"],
        );
        write(
            &worktree.join(".claude/project.env"),
            &format!("WORKER_TRACKER_OWN_KEYS=\"{tree}\"\n"),
        );
        let payload = json!({"cwd": &worktree, "tool_name": TOOL, "tool_input": &input});
        let mut hook = ticket.lead.hook(WORKER);
        hook.env("AGENT_GH_REPO", "o/repo")
            .env("CLAUDE_PROJECT_DIR", &worktree)
            .current_dir(&worktree);
        let verdict = verdict(&run(&mut hook, &payload.to_string()));
        assert_eq!(
            verdict.behavior == "allow",
            allowed,
            "{test}: {}",
            verdict.message
        );
    }
}

#[test]
fn a_write_on_the_workers_own_ticket_with_listed_keys_is_allowed() {
    let ticket = Ticket::new("wpt-own", Some("id body"));
    for input in [
        json!({"id": "12", "body": "done"}),
        json!({"id": 12, "body": "done"}),
        json!({"body": "done", "id": "12"}),
        json!({"id": "12"}),
    ] {
        let verdict = ticket.ask(TOOL, input.clone());
        assert_eq!(verdict.behavior, "allow", "{input}: {}", verdict.message);
    }
}

#[test]
fn an_unset_key_allows_none_and_each_guard_clause_fails_alone() {
    // No key in the project: an id-only call goes the grant route.
    Ticket::new("wpt-unset", None).assert_grant_route(TOOL, json!({"id": "12"}));
    let ticket = Ticket::new("wpt-guards", Some("id body"));
    // Another ticket, a key not listed, and an id held by no key.
    ticket.assert_grant_route(TOOL, json!({"id": "13", "body": "x"}));
    ticket.assert_grant_route(TOOL, json!({"id": "12", "state": "closed"}));
    ticket.assert_grant_route(TOOL, json!({"body": "x"}));
    // The ticket key missing, and the own number in another key while the ticket key names
    // another ticket.
    ticket.assert_grant_route(TOOL, json!({"body": "12"}));
    ticket.assert_grant_route(TOOL, json!({"id": "999", "body": "12"}));
    // The id as a part of a longer value, a nested id, an empty call, a call that is no object.
    ticket.assert_grant_route(TOOL, json!({"id": "112"}));
    ticket.assert_grant_route(TOOL, json!({"id": {"n": "12"}}));
    ticket.assert_grant_route(TOOL, json!({}));
    ticket.assert_grant_route(TOOL, json!("12"));
    // A tool that is no MCP one.
    ticket.assert_grant_route("Task", json!({"id": "12"}));
}

#[test]
fn a_key_that_names_the_repository_must_name_the_workers_own() {
    let ticket = Ticket::new("wpt-repo", Some("issue_number owner repo repository"));
    let own = json!({"issue_number": 12, "owner": "o", "repo": "repo", "repository": "o/repo"});
    let verdict = ticket.ask(TOOL, own);
    assert_eq!(verdict.behavior, "allow", "{}", verdict.message);
    for other in [
        json!({"issue_number": 12, "owner": "x", "repo": "repo"}),
        json!({"issue_number": 12, "owner": "o", "repo": "other"}),
        json!({"issue_number": 12, "repository": "o/other"}),
        json!({"issue_number": 12, "owner": 7}),
    ] {
        ticket.assert_grant_route(TOOL, other);
    }
}

#[test]
fn the_users_own_words_in_an_mcp_call_are_refused_even_on_the_workers_own_ticket() {
    let ticket = Ticket::new("wpt-users-own", Some("id body"));
    // Built here, so the file holds no marker for the worker's own fence to refuse.
    let marker = format!("review-cut{} nothing", ':');
    for body in [
        marker.as_str(),
        "size-waiver for this PR",
        "add it to frozen-allow",
    ] {
        let verdict = ticket.ask(TOOL, json!({"id": "12", "body": body}));
        assert_eq!(verdict.behavior, "deny", "{body}");
        assert!(verdict.id().is_empty(), "{body}: {}", verdict.message);
    }
    // Off the own-ticket path the words are refused too, not sent to the grant route: a foreign
    // id, a key that is no ticket key, an unlisted key, and a call that leaves the sandbox.
    for input in [
        json!({"id": "999", "body": marker}),
        json!({"id": "12", "title": marker}),
        json!({"id": "12", "labels": [marker], "extra": 1}),
        json!({"id": "12", "body": marker, "dangerouslyDisableSandbox": true}),
    ] {
        let verdict = ticket.ask(TOOL, input.clone());
        assert_eq!(verdict.behavior, "deny", "{input}");
        assert!(verdict.id().is_empty(), "{input}: {}", verdict.message);
    }
}

#[test]
fn a_merge_in_an_mcp_input_is_refused_and_a_read_or_prose_is_not() {
    let ticket = Ticket::new("wpt-merge-input", Some("id body query"));
    for body in [
        "mutation { mergePullRequest(input: {pullRequestId: \"x\"}) { clientMutationId } }",
        "mutation { enablePullRequestAutoMerge(input: {pullRequestId: \"x\"}) { clientMutationId } }",
        "mutation { enqueuePullRequest(input: {pullRequestId: \"x\"}) { clientMutationId } }",
        "mutation { mergeBranch(input: {}) { clientMutationId } }",
        "mutation { enableAutoMerge }",
        "MUTATION { MERGEPULLREQUEST }",
        "mutation { enablepullrequestautomerge }",
    ] {
        let verdict = ticket.ask(TOOL, json!({"id": "12", "query": body}));
        assert_eq!(verdict.behavior, "deny", "{body}");
        assert!(verdict.id().is_empty(), "{body}: {}", verdict.message);
    }
    // A REST merge is no name the rule reads: with a key the project lists no more than the own
    // ticket's, it takes the grant route, where the lead reads it.
    ticket.assert_grant_route(
        TOOL,
        json!({"method": "PUT", "path": "/o/repo/pulls/1/merge"}),
    );
    ticket.assert_grant_route(
        TOOL,
        json!({"method": "PUT", "path": "/o/repo/pulls/1/merges"}),
    );
    // An escaped marker is read decoded. The JSON is built here, so no file holds the marker.
    // One backslash in the JSON text is decoded by the parser, two leave a string that itself
    // holds the six characters of an escape, which a server decodes again.
    for bs in ["\\", "\\\\"] {
        let text = format!(r#"{{"id":"12","body":"review{bs}u002dcut{bs}u003a x"}}"#);
        let verdict = ticket.ask(TOOL, serde_json::from_str(&text).expect("JSON"));
        assert_eq!(verdict.behavior, "deny", "{text}");
        assert!(verdict.id().is_empty(), "{}", verdict.message);
    }
    // A continuation joins before a newline blanks (built here, so no file holds the marker),
    // and a name between a newline, tab or carriage return is still read.
    let continued = format!("review-cut\\\n{}", ':');
    let continued_crlf = format!("review-cut\\\r\n{}", ':');
    for input in [
        json!({"id": "12", "body": continued}),
        json!({"id": "12", "body": continued_crlf}),
        json!({"id": "12", "body": "x\nmergePullRequest\t"}),
        json!({"id": "12", "body": "\rmergePullRequest\r\n"}),
        json!({"id": "12", "mergePullRequest": true}),
        json!({"id": "12", "body": {"frozen-allow": true}}),
        json!({"id": "12", "body": [{"deep": {"size-waiver": 1}}]}),
    ] {
        let verdict = ticket.ask(TOOL, input.clone());
        assert_eq!(verdict.behavior, "deny", "{input}");
        assert!(verdict.id().is_empty(), "{input}: {}", verdict.message);
    }
    for body in [
        "ready to merge once CI is green",
        "see review/merge.",
        "edit src/merge.rs",
        "query { pullRequest(number: 1) { mergeable mergeStateStatus } }",
    ] {
        let verdict = ticket.ask(TOOL, json!({"id": "12", "body": body}));
        assert_eq!(verdict.behavior, "allow", "{body}: {}", verdict.message);
    }
}

#[test]
fn an_mcp_tool_that_merges_is_refused_with_no_grant_route() {
    let ticket = Ticket::new("wpt-merge-tool", Some("id body"));
    for tool in [
        "mcp__tracker__merge_pull_request",
        "mcp__tracker__EnableAutoMerge",
        "mcp__queue__enqueue_pull_request",
    ] {
        // Sandboxed or not, with the ticket key or not: a merge-named tool has no grant route.
        for input in [
            json!({"id": "12"}),
            json!({"id": "12", "dangerouslyDisableSandbox": true}),
            json!({"x": 1}),
        ] {
            let verdict = ticket.ask(tool, input.clone());
            assert_eq!(verdict.behavior, "deny", "{tool} {input}");
            assert!(verdict.id().is_empty(), "{tool}: {}", verdict.message);
        }
    }
}

#[test]
fn a_call_that_leaves_the_sandbox_takes_the_grant_route_with_every_key_listed() {
    let ticket = Ticket::new("wpt-unsandboxed", Some("id dangerouslyDisableSandbox"));
    ticket.assert_grant_route(TOOL, json!({"id": "12", "dangerouslyDisableSandbox": true}));
    let kept = ticket.ask(
        TOOL,
        json!({"id": "12", "dangerouslyDisableSandbox": false}),
    );
    assert_eq!(kept.behavior, "allow", "{}", kept.message);
}

const RECORDED: &str = r#"TRACKER_ID_PATTERN='ENG-[0-9]+'
WORKER_TRACKER_ID_PREFIX="ENG-"
WORKER_TRACKER_OWN_KEYS="id body"
"#;

#[test]
fn a_recorded_pattern_alone_prefixes_the_workers_id_for_any_tool() {
    let ticket = prefixed("wpt-pattern", RECORDED);
    let verdict = ticket.ask(TOOL, json!({"id": "ENG-12", "body": "done"}));
    assert_eq!(verdict.behavior, "allow", "{}", verdict.message);
    for input in [
        json!({"id": "12"}),
        json!({"id": 12}),
        json!({"id": "ENG-13"}),
    ] {
        ticket.assert_grant_route(TOOL, input);
    }
}

#[test]
fn a_worker_named_for_a_lettered_id_owns_that_ticket_alone() {
    let ticket = prefixed(
        "wpt-lettered",
        "TRACKER_ID_PATTERN='ENG-[0-9]+'\nWORKER_TRACKER_OWN_KEYS=\"id body\"\n",
    );
    let ask = |tool: &str, input: Value| {
        let payload = json!({"cwd": &ticket.repo, "tool_name": tool, "tool_input": input});
        let mut hook = ticket.lead.hook("w5-ENG-12");
        hook.env("AGENT_GH_REPO", "o/repo")
            .env("CLAUDE_PROJECT_DIR", &ticket.repo)
            .current_dir(&ticket.repo);
        verdict(&run(&mut hook, &payload.to_string()))
    };
    let own = ask(TOOL, json!({"id": "ENG-12"}));
    assert_eq!(own.behavior, "allow", "{}", own.message);
    for (tool, input) in [
        (TOOL, json!({"id": "ENG-1"})),
        (TOOL, json!({"id": "ENG-120"})),
        (TOOL, json!({"id": "12"})),
        (TOOL, json!({"id": 12})),
        (
            "Bash",
            json!({"command": "gh issue comment 12 -R o/repo --body x"}),
        ),
    ] {
        let verdict = ask(tool, input.clone());
        assert!(!verdict.id().is_empty(), "{input}: {}", verdict.message);
    }
}

#[test]
fn blank_keys_refuse_an_id_only_call() {
    for keys in ["", "   "] {
        Ticket::new("wpt-blank", Some(keys)).assert_grant_route(TOOL, json!({"id": "12"}));
    }
}
