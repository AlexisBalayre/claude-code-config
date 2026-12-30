mod common;

use common::{git, hook, merge_fixture, run, write, TempDir};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// The decision of `worker-secrets` on a Bash call: "deny", or "none" when it says nothing.
fn decision(command: &str) -> String {
    let payload = json!({"cwd": "/", "tool_name": "Bash", "tool_input": {"command": command}});
    decided(&mut hook("worker-secrets"), payload)
}

/// Run `hook` on `payload` and read its decision: "none" when it says nothing.
fn decided(hook: &mut Command, payload: Value) -> String {
    let out = run(hook, &payload.to_string());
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

/// The reason `worker-secrets` gives for refusing `payload`.
fn denial(payload: &Value) -> String {
    let out = run(&mut hook("worker-secrets"), &payload.to_string());
    let output: Value = serde_json::from_str(&out.stdout).expect("the decision is JSON");
    assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
    output["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn every_refusal_of_a_subagents_call_says_to_report_back_and_not_to_ask_the_lead() {
    let marker = concat!("review", "-cut:");
    let bash = |command: &str| ("Bash", json!({"command": command}));
    for (tool, input) in [
        bash("op read op://vault/item"),
        bash("fish -c 'echo'"),
        bash("echo 'open"),
        bash(&format!("echo {marker}")),
        ("mcp__tracker__merge_pull_request", json!({})),
    ] {
        let mut payload = json!({"cwd": "/", "tool_name": tool, "tool_input": input});
        let main = denial(&payload);
        assert!(!main.contains("subagent"), "{main}");
        payload["agent_id"] = "a-made-up-agent".into();
        let refused = denial(&payload);
        let ending = "report the refused call back to the session that started you.";
        assert!(refused.ends_with(ending), "{refused}");
        assert!(!refused.contains("give the lead"), "{refused}");
    }
}

#[test]
fn only_the_main_session_is_told_to_give_the_lead_a_secrets_command() {
    // `agent_type` alone is the main thread of a session started with `--agent`.
    let mut payload = json!({"cwd": "/", "tool_name": "Bash",
        "tool_input": {"command": "op read op://vault/item"}, "agent_type": "general-purpose"});
    let own = "A secrets tool is the user's own to run";
    let main = denial(&payload);
    let hand_over = format!("{own}: give the lead the exact command for the user.");
    assert!(main.contains(&hand_over), "{main}");
    payload["agent_id"] = "a-made-up-agent".into();
    let refused = denial(&payload);
    let told = format!("{own}. This call is a subagent's");
    assert!(refused.contains(&told), "{refused}");
}

/// A main checkout with a worktree under it: `same.sh` in both, `changed.sh` that differs and
/// `new.sh` that only the worktree holds.
struct Scripts {
    _scratch: TempDir,
    main: PathBuf,
    worktree: PathBuf,
}

impl Scripts {
    fn new(test: &str) -> Scripts {
        let scratch = TempDir::new(test);
        let main = scratch
            .path()
            .canonicalize()
            .expect("the scratch directory");
        let worktree = main.join(".worktrees/w");
        for (path, trunk, own) in [
            ("same.sh", Some("true\n"), "true\n"),
            ("changed.sh", Some("true\n"), "false\n"),
            ("new.sh", None, "true\n"),
            // Its path in the main checkout is the worktree's own `new.sh`.
            (".worktrees/w/new.sh", None, "true\n"),
        ] {
            if let Some(trunk) = trunk {
                write(&main.join(path), trunk);
            }
            write(&worktree.join(path), own);
        }
        Scripts {
            _scratch: scratch,
            main,
            worktree,
        }
    }

    fn expect(&self, want: &str, commands: &[&str]) {
        self.expect_as("issue-3", want, commands);
    }

    fn expect_as(&self, worker: &str, want: &str, commands: &[&str]) {
        for command in commands {
            let mut call = hook("worker-secrets");
            call.env("CLAUDE_PROJECT_DIR", &self.worktree)
                .env("AGENT_WORKER", worker)
                .env("AGENT_GIT_COMMON_DIR", self.main.join(".git"))
                .env("AGENT_WORK", self.main.join("state"));
            let payload = json!({
                "cwd": self.worktree,
                "tool_name": "Bash",
                "tool_input": {"command": command},
            });
            assert_eq!(decided(&mut call, payload), want, "{command}");
        }
    }
}

#[test]
fn a_github_issue_write_asks_when_the_ticket_is_in_another_tracker() {
    let scripts = Scripts::new("tracker-issue");
    // The key is read from the main checkout, which git names.
    git(&scripts.main, &["init", "--quiet"]);
    let writes = [
        "gh issue comment 3 --body done",
        "gh -R o/r issue edit 3 --title t",
        "ls && gh issue edit 3 -F body.md",
        "gh issue close 3",
        "gh issue reopen 3",
        "gh issue delete 3 --yes",
        "gh issue transfer 3 o/other",
        "gh issue lock 3",
        "gh issue unlock 3",
        "gh issue pin 3",
        "gh issue unpin 3",
        "gh issue develop 3",
        "gh issue -R o/r close 99",
        "GH_REPO=o/r gh issue close 3",
        "{ gh issue close 3; }",
        "gh api -X PATCH repos/o/r/issues/3 -f state=closed",
        "gh api repos/o/r/issues/3/comments -f body=done",
        "gh api -XDELETE 'repos/{owner}/{repo}/issues/3/labels/bug'",
        "gh api /repos/o/r/issues/3",
        "ls | gh api 'repos/o/r/issues/3?per_page=1'",
    ];
    scripts.expect("none", &writes);
    write(
        &scripts.main.join(".claude/project.env"),
        "WORKER_TRACKER_TOOL=\"mcp__tracker__get\"\n",
    );
    scripts.expect("ask", &writes);
    // A pattern records a tracker with no tool, one that does not compile included.
    for pattern in ["ENG-[0-9]+", "("] {
        write(
            &scripts.main.join(".claude/project.env"),
            &format!("TRACKER_ID_PATTERN='{pattern}'\n"),
        );
        scripts.expect("ask", &writes);
    }
    // A tracker id's digits are the GitHub number the worker may take it for.
    scripts.expect_as(
        "w5-ENG-3",
        "ask",
        &["gh api -X PATCH repos/o/r/issues/3 -f state=closed"],
    );
    scripts.expect(
        "none",
        &[
            "gh issue view 3 --comments",
            "gh issue list",
            "gh issue status",
            "gh issue create --title t --body b",
            "gh pr comment 3 --body done",
            "gh issue view 3; gh pr edit 3",
            "gh api repos/o/r/issues/30/comments -f body=done",
            "gh api repos/o/r/pulls/3/comments -f body=done",
            "gh api repos/o/r/issues",
        ],
    );
}

#[test]
fn a_script_that_is_not_the_trunks_copy_asks_and_one_that_is_runs() {
    let scripts = Scripts::new("unreviewed");
    scripts.expect(
        "ask",
        &[
            "bash changed.sh",
            "bash new.sh",
            "sh -eu new.sh",
            "zsh -euo pipefail new.sh",
            "./new.sh",
            "bash .worktrees/w/new.sh",
            "bash missing.sh",
            "bash /etc/profile",
            "ls\nbash new.sh",
            "cd . && bash same.sh",
        ],
    );
    scripts.expect(
        "none",
        &[
            "bash same.sh",
            "./same.sh --flag",
            "bash same.sh 2>&1 | tail -5",
            "bash same.sh > out.log",
            "ls && bash same.sh",
        ],
    );
}

#[test]
fn a_trunk_script_that_another_command_can_write_asks() {
    Scripts::new("rewritten").expect(
        "ask",
        &[
            "echo cmd > same.sh; bash same.sh",
            "bash same.sh & cp new.sh same.sh",
            "cp new.sh same.sh && ./same.sh",
            "bash same.sh | tee same.sh",
        ],
    );
}

#[test]
fn a_sed_that_can_write_still_counts_as_a_write_and_a_print_only_one_does_not() {
    Scripts::new("sed-writes").expect(
        "ask",
        &[
            "sed -i s/a/b/ same.sh; bash same.sh",
            "sed -n 'w same.sh' x; bash same.sh",
            "sed -n 1p x > same.sh; bash same.sh",
            "awk '{print > \"same.sh\"}' x; bash same.sh",
        ],
    );
    Scripts::new("sed-prints").expect(
        "none",
        &[
            "sed -n 1p same.sh; bash same.sh",
            "awk '{print $1}' same.sh; bash same.sh",
        ],
    );
}

#[test]
fn a_pipe_of_both_streams_ends_a_command() {
    Scripts::new("both-streams")
        .expect("ask", &["bash same.sh |& tee same.sh", "ls |& bash new.sh"]);
}

#[test]
fn a_newline_after_an_escaped_backslash_ends_a_command() {
    Scripts::new("escaped").expect("ask", &["echo a\\\\\nbash new.sh", "bash \\\nnew.sh"]);
}

#[test]
fn a_redirect_to_nowhere_is_no_write() {
    Scripts::new("nowhere").expect(
        "none",
        &[
            "ls >/dev/null; bash same.sh",
            "echo x >&2; bash same.sh",
            "ls &>/dev/null && bash same.sh",
            "ls >>/dev/null; bash same.sh",
        ],
    );
}

#[test]
fn a_redirect_to_a_file_is_a_write() {
    Scripts::new("to-file").expect(
        "ask",
        &[
            "echo x >> same.sh; bash same.sh",
            "ls &> same.sh; bash same.sh",
            "echo x >& same.sh; bash same.sh",
            "echo x 2>> same.sh; bash same.sh",
        ],
    );
}

#[test]
fn source_and_dot_are_read_as_bash_is() {
    let scripts = Scripts::new("sourced");
    scripts.expect("ask", &["source new.sh", ". ./changed.sh"]);
    scripts.expect("none", &["source same.sh", ". ./same.sh"]);
}

#[test]
fn a_form_the_accident_check_does_not_read_is_not_asked() {
    Scripts::new("unread").expect(
        "none",
        &[
            "timeout 5 bash new.sh",
            "FOO=1 bash new.sh",
            "bash -c ./new.sh",
            "bash < new.sh",
            "(bash new.sh)",
            "bash $SCRIPT",
            "echo bash new.sh",
        ],
    );
}

#[test]
fn an_mcp_call_with_the_users_own_words_or_a_merge_is_denied_and_a_plain_one_is_not() {
    let call = |tool: &str, input: Value| {
        decided(
            &mut hook("worker-secrets"),
            json!({"cwd": "/", "tool_name": tool, "tool_input": input}),
        )
    };
    let marker = format!("review-cut{} nothing", ':');
    assert_eq!(call("mcp__t__update", json!({"body": marker})), "deny");
    assert_eq!(call("mcp__t__merge_pull_request", json!({})), "deny");
    assert_eq!(
        call(
            "mcp__t__graphql",
            json!({"query": "mutation { mergePullRequest }"})
        ),
        "deny"
    );
    assert_eq!(
        call("mcp__t__update", json!({"body": "ready to merge"})),
        "none"
    );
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
        "AWS secretsmanager list-secrets > o",
        "npm run secrets > /tmp/s.txt",
        "PNPM secrets > o",
        "yarn run secrets.dev > o",
        "SEC''URITY find-generic-password -s item -w > out.txt",
        "(sec\"\"urity help)",
        "X=$(o\\p read x)",
        "aws s''sm get-parameter --name x > o",
        "# Read the token, don't echo it\nSECURITY find-generic-password -s x -w\n# that's all",
        "# see C:\\\nSECURITY help",
        "X=\"$(SECURITY find-generic-password -w)\"",
        "echo \"$(npx op read x)\"",
        "SEC\\\nURITY help > o",
        "o\\\np read x > o",
        "npm run secrets_dev > o",
        "npm run secrets-dev > o",
        "node scripts/secrets.mjs # x",
        "cd \"$(git rev-parse --show-toplevel)\" && ./scripts/secrets.sh",
        "git commit -m \"fix #244\" && python3 tools/load_secrets.py",
        "echo \"started $(date)\"; bash scripts/rotate-secrets.sh",
    ] {
        assert_eq!(decision(command), "deny", "{command}");
    }
}

#[test]
fn a_secrets_tool_behind_a_form_the_split_cannot_read_is_denied() {
    for command in [
        "$x SECURITY help",
        "$HOME/bin/x read",
        "echo $HOME; SECURITY help",
        "function f { op read x; }; f",
        "f() { op read x; }; f",
        "find . -exec op read {} \\;",
        "find . -execdir security help \\;",
        "echo `op read x`",
        "sh -c 'op read x'",
        "bash -lc 'SECURITY help'",
        "eval 'op read x'",
        "bash -l -c 'op read x'",
        "BASH -o pipefail -c 'SECURITY help'",
        "ksh -c 'op read x'",
        "cat x # a note \\\nop read x",
        "# a note \\\nnpm --prefix x run secrets",
        "echo $'x'; ./secrets.sh",
        "./scripts/load_secrets.py > o",
        "./scripts/rotate-secrets.sh > o",
        "(./get_secret.py)",
        "npm --prefix x run secrets",
        "pnpm --filter app run secrets:dev",
        "pnpm exec --filter app op read x",
        "env -P dir op read x",
        "xargs -J % op read %",
        "sudo -E security help",
        "exec -a x op read x",
        "echo $X op read",
        "echo hi\rSECURITY help",
        "aws --cli-read-timeout 5\r ssm get-parameter --name x",
        "ev''al 'op read x'",
        "e\\val 'op read x'",
        "find . -ex''ec op read x {} +",
        "o$'p' item list",
        "s$'ecurity' find-generic-password -s foo -w",
        "o$\"p\" item list",
        "tcsh -c 'op item list'",
        "fish --command 'op item list'",
        "fish -c'op item list'",
        "FISH -c 'echo hi'",
        "/usr/bin/fish --comm 'x'",
        "fish -ic'op read x' # don't",
        "fi''sh -ic'op read x' # don't",
        "fi$'s'h -ic'op read x'",
        "fi$\"s\"h -ic'op read x'",
        "fi$'s'h --command 'x'",
        "echo # '\nfish -ic\"op read x\" #'",
        "echo it's",
        "fish -ic'op read x' <<EOF\nit's\nEOF",
        "fish -ic$'op read x'",
        "fish -ic'op read x'",
        "fish -iC'op read x'",
        "fish\t-c'op read x'",
        "fish --comm 'x'",
        "fish -c 'echo hi'",
        "fish --c 'op read x'",
        "fish -C 'op read x'",
        "csh -c 'op item list'",
        "rbash -c 'op item list'",
        "ash -c 'op item list'",
        "mksh -c 'op item list'",
        "cat x #note\\\nop read x",
        "#note\\\nnpm --prefix x run secrets",
        "npx --registry https://r op read x",
        "bunx --bun security help",
        "pnpm exec --filter app SECURITY help",
        "${ op read x; }",
    ] {
        assert_eq!(decision(command), "deny", "{command:?}");
    }
}

#[test]
fn a_benign_call_near_an_unreadable_form_is_left_alone() {
    for command in [
        "echo $HOME",
        "find . -name x -exec ls {} \\;",
        "bash -c 'ls'",
        "fish script.fish",
        "fish -l script.fish",
        "echo $HOME fish script.fish",
        "echo $HOME; fi$'s'h script.fish",
        "function f { ls; }; f",
        "npm --prefix x run build",
        "pnpm exec --filter app vitest",
        "env -P dir ls",
        "xargs -J % echo %",
        "cat secrets.md",
        "echo `date`",
        "git diff -- tools/hooks-rs/tests/worker_secrets.rs > o",
        "git commit -m \"evaluate the vault design\"",
        "echo retrieval security",
        "echo \"STATUS 1: #1 refuse secrets forms\" > o",
    ] {
        assert_eq!(decision(command), "none", "{command:?}");
    }
}

#[test]
fn a_repository_named_fish_in_a_gh_issue_or_pr_call_is_no_inline_code() {
    for command in [
        "gh issue comment 5 -R o/fish --body ok",
        "gh pr comment 5 --repo o/fish --body ok",
        "gh issue view 5 --repo=o/fish --comments",
        "gh issue create --title 'a title' -R o/fish --body ok",
        // The `#`, `$` and backtick send the call to the word scan.
        "gh issue comment 5 -R o/fish --body 'see #5, $HOME and `ls`'",
        // The unreadable-shell list skips `fish` too, so a tool's name in the body stays text.
        "gh issue comment 5 -R o/fish --body 'the op tool'",
        // Blanks and newlines around the call are not part of it.
        " \t\n gh issue comment 5 -R o/fish --body ok\n \t",
        // The name is matched in any letter case, as the shell list matches it.
        "gh issue comment 5 -R o/Fish --body 'the op tool'",
    ] {
        assert_eq!(decision(command), "none", "{command:?}");
    }
}

#[test]
fn a_repository_named_fish_does_not_open_a_call_that_can_run_fish() {
    for command in [
        "/usr/bin/fish -c 'x'",
        // `$_` reads the repository name back.
        "gh issue view 5 -R o/fish; env ${_##*/} -c 'echo hi'",
        "gh issue view 5 -R o/fish && env ${_##*/} -c 'echo hi'",
        "gh issue view 5 -R o/fish\nenv ${_##*/} -c 'echo hi'",
        "gh issue view 5 -R o/fish # '\nenv ${_##*/} -c x #'",
        "gh issue view 5 -R o/fish; fish -c 'x'",
        "gh x -R bin/fish -c 'x'",
        "gh prx fish -c 'x'",
        "gh codespace ssh -- fish -c 'x'",
        "X=1 gh issue view 5 -R o/fish --comments",
        "env pr fish -c 'x'",
        // Only `fish` is skipped: another shell's name still sends the call to the word scan.
        "gh issue comment 5 -R o/bash --body 'the op tool'",
    ] {
        assert_eq!(decision(command), "deny", "{command:?}");
    }
}

/// The reason text of the deny on a Bash call.
fn reason(command: &str) -> String {
    let payload = json!({"cwd": "/", "tool_name": "Bash", "tool_input": {"command": command}});
    let out = run(&mut hook("worker-secrets"), &payload.to_string());
    let output: Value = serde_json::from_str(&out.stdout).expect("the decision is JSON");
    output["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn each_deny_carries_its_own_advice() {
    let own = "is the user's own to run";
    // A call the splitter cannot read is the worker's to rewrite, not the user's to run.
    let unread = reason("echo it's");
    assert!(unread.contains("rewrite it"), "{unread}");
    assert!(!unread.contains(own), "{unread}");
    for command in ["fish -ic'op read x'", "SECURITY help", "fi$'s'h -c 'x'"] {
        let text = reason(command);
        assert!(text.contains(own), "{command}: {text}");
    }
}

#[test]
fn a_backslash_newline_does_not_split_a_secrets_call() {
    for command in [
        "aws --region us-east-1 \\\n  ssm get-parameter --name x",
        "SECURITY \\\n help",
    ] {
        assert_eq!(decision(command), "deny", "{command}");
    }
    // An escaped backslash ends the line: the next one is a command of its own.
    assert_eq!(decision("echo \\\\\nSECURITY help"), "deny");
}

#[test]
fn a_call_the_parser_refuses_that_names_no_secrets_tool_is_left_alone() {
    for command in [
        "echo hi > out.txt",
        "git status 2> err",
        "ls $(pwd)",
        "aws s3 ls > o",
        "aws SSM_x > o",
        "aws ssm-x > o",
        "my_security-x > o",
        "npm test > o",
        "echo hi # a note",
        // An escaped backslash, then a real newline: sec and urity stay apart.
        "SEC\\\\\nURITY help > o",
        // Only the first newline is dropped: the second still splits.
        "SEC\\\n\nURITY help > o",
        "npm run secretsfoo > o",
        "pnpm secretsmanager > o",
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

/// The decision on a call from `cwd` with `AGENT_WORK` set to `work`.
fn decision_in(command: &str, cwd: &str, work: &str) -> String {
    let payload = json!({"cwd": cwd, "tool_name": "Bash", "tool_input": {"command": command}});
    let out = run(
        hook("worker-secrets").env("AGENT_WORK", work),
        &payload.to_string(),
    );
    assert_eq!(out.code, 0, "{}", out.text());
    if out.stdout.is_empty() {
        "none".to_owned()
    } else {
        "deny".to_owned()
    }
}

#[test]
fn a_path_component_named_for_a_tool_in_the_state_directory_or_the_project_is_not_a_word() {
    let scratch = TempDir::new("secrets-paths");
    let project = scratch.path().join("vault");
    std::fs::create_dir_all(&project).expect("create the project");
    git(&project, &["init", "-q"]);
    let project_path = project.canonicalize().expect("resolve the project");
    let project = project_path.display().to_string();
    let work = "/home/u/.agent-work/security";
    let status = format!("echo \"STATUS $(date -u): #1 x\" >> {work}/handoffs/2026-01-31-w-1.md");
    assert_eq!(decision_in(&status, &project, work), "none");
    let merge = format!(
        "! {{ find '{project}/.git/refs' -type l || echo 'find failed'; }} | grep . && test ! -L '{project}/tools' && echo ok > {project}/o"
    );
    assert_eq!(decision_in(&merge, &project, work), "none");
    // The call's own words still count, and a path elsewhere is not stripped.
    assert_eq!(decision_in("SECURITY help > o", &project, work), "deny");
    assert_eq!(decision_in("echo x > /srv/vault/o", &project, work), "deny");
    // A launched worker runs in a linked worktree: the root is still the main checkout.
    git(
        &project_path,
        &["commit", "-q", "--allow-empty", "-m", "init"],
    );
    git(
        &project_path,
        &["worktree", "add", "-q", "-b", "w", ".worktrees/w"],
    );
    let linked = format!("{project}/.worktrees/w");
    assert_eq!(decision_in(&status, &linked, work), "none");
    assert_eq!(decision_in(&merge, &linked, work), "none");
    assert_eq!(decision_in("SECURITY help > o", &linked, work), "deny");
}

/// The command `worker-merge` prints and stores for worker `w-1`, as it makes it: the one text
/// that the stored-command check has to let through.
fn stored_merge() -> &'static str {
    static COMMAND: OnceLock<String> = OnceLock::new();
    COMMAND.get_or_init(|| {
        let tmp = TempDir::new("stored-merge-real");
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let made = merge_fixture(&root, "feature/issue-1");
        let work = root.join("work");
        let out = run(
            hook("worker-merge")
                .arg("w-1")
                .current_dir(&made.main)
                .env("AGENT_WORK", &work),
            "",
        );
        assert_eq!(out.code, 0, "{}", out.text());
        std::fs::read_to_string(work.join("merge-command.w-1")).expect("the stored command")
    })
}

/// The decision of `worker-secrets` for worker `w-1`, when `stored_by` has the real merge
/// command stored. `leave_sandbox` is the call's `dangerouslyDisableSandbox`, left out of the
/// input on `None`.
fn decision_of_worker(stored_by: &str, command: &str, leave_sandbox: Option<bool>) -> String {
    // A directory of its own for each call: the tests run in parallel in one process.
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let state = TempDir::new(&format!("stored-merge-command-{call}"));
    std::fs::write(
        state.path().join(format!("merge-command.{stored_by}")),
        stored_merge(),
    )
    .unwrap();
    let mut input = json!({"command": command});
    if let Some(flag) = leave_sandbox {
        input["dangerouslyDisableSandbox"] = json!(flag);
    }
    let mut hook = hook("worker-secrets");
    hook.env("AGENT_WORKER", "w-1")
        .env("AGENT_WORK", state.path());
    decided(
        &mut hook,
        json!({"cwd": "/", "tool_name": "Bash", "tool_input": input}),
    )
}

/// The decision for worker `w-1`, whose own stored merge command is the real one.
fn decision_for_stored(command: &str, leave_sandbox: Option<bool>) -> String {
    decision_of_worker("w-1", command, leave_sandbox)
}

#[test]
fn the_stored_merge_command_gets_no_deny() {
    assert_eq!(decision(stored_merge()), "deny");
    assert_eq!(decision_for_stored(stored_merge(), Some(false)), "none");
}

#[test]
fn the_stored_merge_command_with_no_sandbox_flag_gets_no_deny() {
    assert_eq!(decision_for_stored(stored_merge(), None), "none");
}

#[test]
fn the_stored_merge_command_one_byte_off_is_denied() {
    let changed = format!("{} ", stored_merge());
    assert_eq!(decision_for_stored(&changed, Some(false)), "deny");
}

#[test]
fn the_stored_merge_command_outside_the_sandbox_is_denied() {
    assert_eq!(decision_for_stored(stored_merge(), Some(true)), "deny");
}

#[test]
fn another_workers_stored_merge_command_is_denied() {
    assert_eq!(
        decision_of_worker("w-2", stored_merge(), Some(false)),
        "deny"
    );
}

#[test]
fn a_review_marker_in_a_bash_call_is_denied() {
    let cut = concat!("review-", "cut:");
    let overrule = concat!("Review-", "Overrule:");
    for command in [
        format!("gh pr comment 5 --body '{cut} src/a.ts:10 #400'"),
        format!("gh issue comment 7 -R o/r --body '{overrule} src/a.ts:10'"),
        format!("gh pr comment 5 --body \"x\n{cut} a:1 #2\""),
        // A backslash outside quotes in a comment is refused by the comment check before this one.
        format!("echo {}", concat!("review\\-", "cut: a:1")),
        format!(
            "gh pr comment 5 --body {}",
            concat!("review-\"cut", "\": a:1")
        ),
        format!(
            "gh pr comment 5 --body {}",
            concat!("rev''iew-", "cut: a:1")
        ),
        format!(
            "gh pr comment 5 --body \"{}\n: a:1\"",
            concat!("review-", "cut\\")
        ),
    ] {
        assert_eq!(decision(&command), "deny", "{command}");
    }
    assert_eq!(
        decision("gh pr comment 5 --body 'the review-cut word'"),
        "none"
    );
}
