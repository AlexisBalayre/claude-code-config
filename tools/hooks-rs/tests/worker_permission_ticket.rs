mod common;

use common::{run, verdict, write, Lead, Verdict, WORKER};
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
        hook.current_dir(&self.repo);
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
    // The id as a part of a longer value, a nested id, an empty call, a call that is no object.
    ticket.assert_grant_route(TOOL, json!({"id": "112"}));
    ticket.assert_grant_route(TOOL, json!({"id": {"n": "12"}}));
    ticket.assert_grant_route(TOOL, json!({}));
    ticket.assert_grant_route(TOOL, json!("12"));
    // A tool that is no MCP one.
    ticket.assert_grant_route("Task", json!({"id": "12"}));
}

#[test]
fn blank_keys_refuse_an_id_only_call() {
    for keys in ["", "   "] {
        Ticket::new("wpt-blank", Some(keys)).assert_grant_route(TOOL, json!({"id": "12"}));
    }
}
