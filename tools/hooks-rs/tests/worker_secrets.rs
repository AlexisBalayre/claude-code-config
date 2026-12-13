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
        "npm --prefix x run build",
        "pnpm exec --filter app vitest",
        "env -P dir ls",
        "xargs -J % echo %",
        "cat secrets.md",
        "git diff -- tools/hooks-rs/tests/worker_secrets.rs > o",
        "git commit -m \"evaluate the vault design\"",
        "echo retrieval security",
        "echo \"STATUS 1: #1 refuse secrets forms\" > o",
    ] {
        assert_eq!(decision(command), "none", "{command:?}");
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
        format!(
            "gh pr comment 5 --body {}",
            concat!("review\\-", "cut: a:1")
        ),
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

/// A main checkout and its linked worktree: `same.sh` is the trunk's copy, `new.sh` is in no
/// trunk and `changed.sh` differs from it.
struct Scripts {
    _scratch: TempDir,
    main: PathBuf,
    worktree: PathBuf,
}

impl Scripts {
    fn new(test: &str) -> Scripts {
        let scratch = TempDir::new(test);
        let main = scratch.path().canonicalize().expect("resolve the temp dir");
        let worktree = main.join(".worktrees/w");
        for dir in [&main, &worktree] {
            std::fs::create_dir_all(dir.join("sub")).expect("create the directories");
            write(&dir.join("same.sh"), "echo same\n");
            write(&dir.join("sub/same.sh"), "echo same\n");
        }
        write(&main.join("changed.sh"), "echo trunk\n");
        write(&worktree.join("changed.sh"), "echo mine\n");
        write(&worktree.join("new.sh"), "echo new\n");
        let binary = "\u{7f}ELF\u{2}\u{1}\u{1}\0\0\0\0\0\0\0\0\0";
        write(&worktree.join("tool"), binary);
        std::fs::create_dir_all(worktree.join(".claude")).expect("create the directories");
        write(&worktree.join(".claude/tool"), binary);
        write(&worktree.join("nul-script"), "#!/bin/sh\necho x\n#\0\n");
        write(
            &worktree.join("magic-script"),
            "\u{7f}ELF\necho x\necho y\n#\0\n",
        );
        for dir in [&main, &worktree] {
            write(&dir.join("sub/changed.sh"), "echo trunk\n");
        }
        Scripts {
            _scratch: scratch,
            main,
            worktree,
        }
    }

    fn expect(&self, want: &str, commands: &[&str]) {
        let cwd = self.worktree.display().to_string();
        for command in commands {
            let mut hook = hook("worker-secrets");
            hook.env("CLAUDE_PROJECT_DIR", &self.worktree)
                .env("AGENT_GIT_COMMON_DIR", self.main.join(".git"))
                .env("AGENT_WORK", self.main.join("state"));
            let payload =
                json!({"cwd": cwd, "tool_name": "Bash", "tool_input": {"command": command}});
            assert_eq!(decided(&mut hook, payload), want, "{command}");
        }
    }
}

#[test]
fn a_script_that_is_the_trunks_copy_runs() {
    Scripts::new("script-same").expect(
        "none",
        &[
            "bash same.sh",
            "sh ./same.sh --flag value",
            "zsh -eu -o pipefail same.sh",
            "source same.sh",
            ". ./same.sh",
            "./same.sh",
            "bash < same.sh",
            "FOO=1 timeout 5 bash same.sh",
            "set -e; bash same.sh",
            "cd ./sub && bash same.sh",
            "bash same.sh > out.log 2>&1",
            "bash same.sh 2>&1 | tail -5",
            "bash \\\n same.sh",
        ],
    );
}

#[test]
fn a_script_that_is_new_or_differs_from_the_trunk_asks() {
    Scripts::new("script-new").expect(
        "ask",
        &[
            "bash new.sh",
            "bash changed.sh",
            "sh -x new.sh",
            "./new.sh",
            "bash < new.sh",
            "bash missing.sh",
            "bash /etc/profile",
            "cat new.sh | bash",
            "bash --rcfile new.sh -i",
            "bash -c 'bash new.sh'",
            "bash -c \"$CODE\"",
            "eval 'sh new.sh'",
            "bash <<'EOF'\n./new.sh\nEOF",
            "bash <<< 'sh new.sh'",
            "find . -exec sh new.sh \\;",
            "xargs bash",
            "xargs bash -c",
            "bash $SCRIPT",
            "bash *.sh",
            "$(which bash) new.sh",
            "echo \"$(bash new.sh)\"",
            "echo `bash new.sh`",
            "if true; then bash new.sh; fi",
            "cd sub && bash same.sh",
            "cd \"$D\" && bash same.sh",
            "cd && bash same.sh",
            "cd ./sub && bash changed.sh",
            "/tmp/absent.sh",
            "~/absent.sh",
            "./nul-script",
            "/bin/bash new.sh",
            "BASH new.sh",
            "=bash new.sh",
            "noglob source new.sh",
            "nocorrect source new.sh",
            "X+=1 bash new.sh",
            "repeat 2 bash new.sh",
            "if true { bash new.sh }",
            "env -S 'bash new.sh'",
            "env -S'bash new.sh'",
            "trap 'bash new.sh' EXIT",
            "ls *(e:'bash new.sh':)",
            "find . -execdir sh new.sh \\;",
            "find . -ok sh new.sh \\;",
            "find . -okdir sh new.sh \\;",
            "bash --rcfile same.sh new.sh",
            "cat new.sh | bash -s same.sh",
            "cat new.sh | (bash)",
            "{ bash; } < new.sh",
            "(bash) < new.sh",
            "cat new.sh | { echo a; bash; }",
            "exec 3<new.sh; bash <&3",
            "bash <(cat new.sh)",
            "cat <<-EOF\n\tx\n\tEOF\nbash new.sh",
            "case x in x) bash new.sh;; esac",
            "(( n = 1<<3 ))\nbash new.sh",
            "echo $'\\'' ; bash new.sh # '",
            "echo $(case x in x) bash new.sh;; esac)",
            "echo `echo \\`bash new.sh\\``",
            "cat <<EOF\n\tEOF\necho '\nEOF\nbash new.sh\n# '",
            "bash same.sh\r",
            "xargs bash <<< new.sh",
            "./magic-script",
        ],
    );
}

#[test]
fn a_move_the_hook_cannot_follow_asks() {
    Scripts::new("script-moves").expect(
        "ask",
        &[
            "cd .. && bash same.sh",
            "cd ./sub/.. && bash same.sh",
            "cd /proc/self/cwd && bash same.sh",
            "env -C sub bash same.sh",
            "env --chdir=sub bash same.sh",
            "sudo -D sub bash same.sh",
        ],
    );
}

#[test]
fn a_wrapper_flag_the_hook_does_not_list_asks() {
    Scripts::new("script-flags").expect(
        "ask",
        &[
            "env -iu FOO bash new.sh",
            "timeout -vs KILL 5 bash new.sh",
            "xargs -rd x bash",
            "sudo -nu root bash new.sh",
            "env -S./new.sh",
            "env --split-string=./new.sh",
        ],
    );
}

#[test]
fn a_shell_that_can_read_more_than_the_file_named_asks() {
    Scripts::new("script-inputs").expect(
        "ask",
        &[
            "cat new.sh | bash <same.sh",
            "cat new.sh | bash <<< ls",
            "bash <new.sh <same.sh",
            "bash <same.sh <<< ls",
            "bash <same.sh <<EOF\nls\nEOF",
            "cat new.sh | bash 3<same.sh",
            "bash <new.sh 3<same.sh",
            "bash {fd}<same.sh",
        ],
    );
}

#[test]
fn a_form_the_reader_does_not_follow_asks() {
    Scripts::new("script-forms").expect(
        "ask",
        &[
            "ls 2>&-; bash new.sh",
            "ls >&-; bash new.sh",
            "cat <<--EOF\nx\n-EOF\nbash new.sh",
            "[[ 'a[$(./new.sh)]' -eq 0 ]]",
            "[[ -f new.sh ]] || echo no",
            "(( n = 1 ))",
            "echo $((1+2))",
            "let 'a[$(./new.sh)]'",
            "x='a[$(./new.sh)]'; let x",
            "printf -v 'a[`./new.sh`]' x",
            "echo ${x@P}",
            "x=new.sh; bash ${~x}",
            "echo $~x",
            "echo $'x'",
            "echo $HOME; fi$'s'h script.fish",
            "echo `date`",
            "x=$(cat f); let x",
            "x=$(cat f); declare -i y=x",
            "x=$(cat f); a[x]=1",
            "x=$(cat f); integer y=x",
            "cat <<EOF\n`./new.sh`\nEOF",
            "cat <<EOF\n${x@P}\nEOF",
            "cat <<EOF\n$((1))\nEOF",
        ],
    );
}

#[test]
fn source_and_dot_are_judged_like_bash() {
    Scripts::new("script-source").expect(
        "ask",
        &[
            "source new.sh",
            ". new.sh",
            "source changed.sh",
            ". ./changed.sh",
            "ls && builtin source new.sh",
        ],
    );
}

#[test]
fn a_trunk_script_asks_when_another_command_of_the_call_can_write_it() {
    Scripts::new("script-writer").expect(
        "ask",
        &[
            "echo cmd > same.sh; bash same.sh",
            "bash same.sh & cp other same.sh",
            "cp other same.sh && ./same.sh",
            "bash same.sh | tee log",
            "> same.sh; bash same.sh",
            "for i in 1 2; do bash same.sh; done",
            "echo $(cp other same.sh); bash same.sh",
            "echo \"$(cp other same.sh)\"; bash same.sh",
            "cat <<EOF; bash same.sh\n$(cp other same.sh)\nEOF",
            "bash same.sh; bash same.sh",
            "X=1; bash same.sh",
            "cp other tool; ./tool",
            "bash same.sh ./new.sh >> same.sh",
            "bash -c 'ls' > same.sh; bash same.sh",
        ],
    );
}

#[test]
fn a_call_that_can_make_a_name_run_another_file_asks() {
    Scripts::new("script-names").expect(
        "ask",
        &[
            "PATH=. ls",
            "env PATH=. ls",
            "export PATH=\"$PWD:$PATH\"",
            "path=(. $path); ls",
            "BASH_ENV=new.sh bash same.sh",
            "ZDOTDIR=. zsh same.sh",
            "alias ls=./new.sh",
            "ls() { ./new.sh; }",
            "function ls { ./new.sh; }",
            "f() { echo hi; }",
            "function f { ls; }; f",
            "PATH+=:.; ls",
            "FPATH=. ls",
            "fpath=(. $fpath); ls",
            "ENV=new.sh sh same.sh",
            "typeset PATH=.",
            "declare -x PATH=.",
            "local PATH=.",
            "readonly PATH=.",
            "read PATH",
            "printf -v PATH .",
            "for PATH in .; do ls; done",
            "hash ls=./new.sh",
            "hash -p ./new.sh ls; ls",
            "PATH[0]=. ls",
            "declare -n x=PATH",
            "mapfile -t path < new.sh",
            "mapfile -C ./new.sh -c 1 x",
            "readarray PATH",
            ": ${BASH_ENV:=new.sh}; bash same.sh",
            "BASH_CMDS[ls]=./new.sh; ls",
            "aliases[ls]=./new.sh",
            "PS4='+ ' bash -x same.sh",
            "set -A path .",
        ],
    );
}

#[test]
fn a_call_that_runs_no_script_of_the_workers_gets_no_decision() {
    Scripts::new("script-none").expect(
        "none",
        &[
            "ls && cargo test",
            "/bin/ls; /bin/ls",
            "cd ./sub && cd ./sub && ls",
            "git push origin feature/issue-1",
            "echo \"STATUS $(date -u +'%Y-%m-%d %H:%M'): #1 done; next: none\" >> handoff.md",
            "/bin/ls new.sh",
            "./tool --flag",
            "cat new.sh; echo 'bash new.sh'",
            "ls # ; bash new.sh",
            "[ -f new.sh ] && echo yes",
            "bash --version",
            "xargs bash same.sh",
            "find . -exec rm {} +",
            "find . -print0 | xargs -0 -r rm",
            "command -v cargo",
            "nice -n5 bash same.sh",
            "timeout --signal=KILL 5 bash same.sh",
            "env -uFOO bash same.sh",
            "echo ${HOME} $x; (ls); git log @{1}",
            "echo '- [x] `bash new.sh`'",
            "cp a b; /bin/ls",
            "cp a b; ./.claude/tool",
            "declare -a b; echo 'x[y] = z' 'a[0]=1'",
            "git commit -m \"$(cat <<'EOF'\nfix: source new.sh\n\n. new.sh\nEOF\n)\"",
            "cat > notes <<'EOF'\nbash new.sh\nEOF",
        ],
    );
}

#[test]
fn a_secrets_deny_comes_before_the_ask_for_a_script() {
    Scripts::new("script-deny").expect("deny", &["bash new.sh; security help"]);
}

#[test]
fn a_copy_in_the_worktree_reached_through_the_main_checkouts_path_asks() {
    let scripts = Scripts::new("script-nested");
    write(&scripts.worktree.join(".worktrees/w/new.sh"), "echo new\n");
    scripts.expect("ask", &["bash .worktrees/w/new.sh"]);
}

#[test]
fn a_script_in_the_handoffs_and_a_long_chain_of_cds_ask() {
    let scripts = Scripts::new("script-places");
    let handoff = scripts.main.join("state/handoffs/x.sh");
    write(&handoff, "echo x\n");
    let cds = "cd ./d && ".repeat(40);
    scripts.expect(
        "ask",
        &[
            &handoff.display().to_string(),
            &format!("{cds}bash same.sh"),
        ],
    );
}

#[test]
fn with_no_main_checkout_named_no_script_is_reviewed() {
    let scripts = Scripts::new("script-unset");
    let mut hook = hook("worker-secrets");
    hook.current_dir(&scripts.worktree)
        .env("CLAUDE_PROJECT_DIR", &scripts.worktree)
        .env_remove("AGENT_GIT_COMMON_DIR");
    let payload = json!({"cwd": scripts.worktree, "tool_name": "Bash",
        "tool_input": {"command": "bash same.sh"}});
    assert_eq!(decided(&mut hook, payload), "ask");
}
