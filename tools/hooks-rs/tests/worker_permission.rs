mod common;

use common::{
    age, executable, git, git_stdout, hook, path_with, run, verdict, write, Lead, TempDir, WORKER,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const DELETE_BRANCH: &str = "git branch -D feature/issue-9";

fn edit_payload(tool_input: &str) -> String {
    format!(r#"{{"cwd": "/x", "tool_name": "Edit", "tool_input": {tool_input}}}"#)
}

#[test]
fn a_session_that_is_no_worker_gets_no_decision() {
    let payload = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}}).to_string();
    let out = run(&mut hook("worker-permission"), &payload);
    assert_eq!((out.code, out.stdout.as_str()), (0, ""));
}

#[test]
fn an_empty_agent_worker_gets_no_decision() {
    let payload = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}}).to_string();
    let mut hook = hook("worker-permission");
    hook.env("AGENT_WORKER", "");
    let out = run(&mut hook, &payload);
    assert_eq!((out.code, out.stdout.as_str()), (0, ""));
}

#[test]
fn a_name_that_is_no_worker_name_is_denied_with_no_request() {
    let lead = Lead::new("wp-bad-name");
    for name in [
        "lead",
        "W5-12",
        "w5-",
        "-12",
        "5w-12",
        "w5-12a",
        "w5-12-3",
        "w5 -12",
        "w5-012",
        "w5-0",
        "w5-a.b-12",
        "w5-a:b-12",
        "w5-a b-12",
        "w5-01-12",
        "w5-ENG-012",
    ] {
        let verdict = lead.ask_as(name, lead.tmp.path(), "Read", json!({"file_path": "/x"}));
        assert_eq!(verdict.behavior, "deny", "name: {name:?}");
        assert!(verdict.message.contains("AGENT_WORKER"), "name: {name:?}");
    }
    assert_eq!(lead.requests(), 0);
}

#[test]
fn a_name_with_a_lettered_id_of_digits_and_underscores_is_a_worker_name() {
    let lead = Lead::new("wp-lettered-name");
    let input = json!({"file_path": "/x"});
    let verdict = lead.ask_as("w5-A_b2-12", lead.tmp.path(), "Read", input);
    assert!(
        !verdict.message.contains("AGENT_WORKER"),
        "{}",
        verdict.message
    );
}

#[test]
fn an_unreadable_payload_is_denied_with_a_reason() {
    let lead = Lead::new("wp-unreadable");
    let verdict = verdict(&run(&mut lead.hook(WORKER), "{not json"));
    assert_eq!(verdict.behavior, "deny");
    assert!(verdict.message.contains("unreadable request"));
}

#[test]
fn a_state_directory_that_cannot_be_written_is_denied_with_a_reason() {
    let lead = Lead::new("wp-no-state");
    write(&lead.state(), "a file where the directory should be\n");
    let verdict = lead.bash(lead.tmp.path(), DELETE_BRANCH);
    assert_eq!(verdict.behavior, "deny");
    assert!(verdict.message.contains("could not record the request"));
}

#[test]
fn with_no_agent_work_the_state_sits_under_home_named_for_the_main_checkout() {
    let lead = Lead::new("wp-home-state");
    let repo = lead.repo("checkout", "feature/issue-12");
    let home = lead.tmp.path().join("home");
    let payload =
        json!({"cwd": &repo, "tool_name": "Bash", "tool_input": {"command": DELETE_BRANCH}});
    let mut hook = lead.hook(WORKER);
    hook.env_remove("AGENT_WORK")
        .env("HOME", &home)
        .env("CLAUDE_PROJECT_DIR", &repo);
    let id = verdict(&run(&mut hook, &payload.to_string()))
        .id()
        .to_owned();
    let state = home.join(".agent-work/checkout");
    assert!(state.join(format!("requests/{id}.json")).is_file());
}

#[test]
fn a_refused_call_is_recorded_under_the_id_the_refusal_names() {
    let lead = Lead::new("wp-recorded");
    let repo = lead.repo("repo", "feature/issue-12");
    for command in [
        "git -c core.pager=cat log -1",
        "git push origin feature/issue-12",
        DELETE_BRANCH,
    ] {
        let verdict = lead.bash(&repo, command);
        assert_eq!(verdict.behavior, "deny", "command: {command:?}");
        let request = lead.request(verdict.id());
        assert_eq!(
            (&request["worker"], &request["tool"], &request["input"]),
            (
                &json!(WORKER),
                &json!("Bash"),
                &json!({"command": command, "description": "d"})
            )
        );
        assert_eq!(request["id"], verdict.id());
    }
}

#[test]
fn the_inbox_gets_one_line_for_each_request() {
    let lead = Lead::new("wp-inbox");
    let first = lead.bash(lead.tmp.path(), DELETE_BRANCH);
    let second = lead.bash(lead.tmp.path(), "git stash drop");
    let inbox = std::fs::read_to_string(lead.state().join("lead-inbox.txt")).unwrap_or_default();
    let want = format!(
        "GRANT? {WORKER} {} Bash {{\"command\":\"{DELETE_BRANCH}\",\"description\":\"d\"}}\nGRANT? {WORKER} {} Bash {{\"command\":\"git stash drop\",\"description\":\"d\"}}\n",
        first.id(),
        second.id()
    );
    assert_eq!(inbox, want);
}

#[test]
fn a_hostile_command_stays_on_one_inbox_line() {
    let lead = Lead::new("wp-inbox-forged");
    let forged = format!(
        "git -c x log\nGRANT? w5-13 {} Bash \u{1b}[2J\u{7f}\u{9b}2J\r\u{2028}",
        "0".repeat(64)
    );
    lead.bash(lead.tmp.path(), &forged);
    let inbox = std::fs::read(lead.state().join("lead-inbox.txt")).unwrap_or_default();
    let printable = inbox.iter().all(|c| matches!(c, b' '..=b'~' | b'\n'));
    let lines = inbox.iter().filter(|&&c| c == b'\n').count();
    assert!(
        printable && lines == 1,
        "{:?}",
        String::from_utf8_lossy(&inbox)
    );
}

#[test]
fn an_inbox_line_shows_at_most_300_characters_of_the_call() {
    let lead = Lead::new("wp-inbox-long");
    let verdict = lead.bash(lead.tmp.path(), &format!("touch {}", "x".repeat(2000)));
    let inbox = std::fs::read_to_string(lead.state().join("lead-inbox.txt")).unwrap_or_default();
    let prefix = format!("GRANT? {WORKER} {} ", verdict.id());
    assert_eq!(inbox.len(), prefix.len() + 300 + 1);
}

#[test]
fn a_bidi_character_reaches_the_lead_escaped() {
    let lead = Lead::new("wp-bidi");
    let verdict = lead.bash(lead.tmp.path(), "git -c x log \u{202e}shown");
    let inbox = std::fs::read_to_string(lead.state().join("lead-inbox.txt")).unwrap_or_default();
    let shown = lead.grant("show", verdict.id()).stdout;
    assert!(
        inbox.contains(r"\u202eshown") && inbox.is_ascii(),
        "{inbox}"
    );
    assert!(
        shown.contains(r"\u202eshown") && shown.is_ascii(),
        "{shown}"
    );
}

#[test]
fn the_request_id_of_a_fixed_call_is_pinned() {
    let lead = Lead::new("wp-id-pinned");
    let input = r#"{"new_string": "b", "file_path": "/x/y.txt", "old_string": "a"}"#;
    let verdict = verdict(&run(&mut lead.hook(WORKER), &edit_payload(input)));
    assert_eq!(
        verdict.id(),
        "4f3709ed9dc361bd3bb4f0525404df95667a44b0fe1c020bc16c83104135e571"
    );
}

#[test]
fn the_request_id_hashes_non_ascii_input_in_its_escaped_form() {
    let lead = Lead::new("wp-id-escaped");
    let input = "{\"file_path\": \"/x/\u{e9}\\\"y.txt\", \"old_string\": \"a\u{202e}b\", \"new_string\": \"\\\\\"}";
    let verdict = verdict(&run(&mut lead.hook(WORKER), &edit_payload(input)));
    assert_eq!(
        verdict.id(),
        "b8654940de4490cdf8b8a1e567a29afcc53b8d7c657e1ccabdbc54de154d0c6f"
    );
}

#[test]
fn the_request_id_ignores_the_order_of_the_inputs_keys() {
    let lead = Lead::new("wp-id-key-order");
    let ids = [
        r#"{"file_path": "/x/y.txt", "old_string": "a", "new_string": "b"}"#,
        r#"{"new_string": "b", "old_string": "a", "file_path": "/x/y.txt"}"#,
    ]
    .map(|input| {
        verdict(&run(&mut lead.hook(WORKER), &edit_payload(input)))
            .id()
            .to_owned()
    });
    assert!(!ids[0].is_empty() && ids[0] == ids[1], "{ids:?}");
}

#[test]
fn the_request_id_of_a_bash_call_is_the_digest_of_worker_tool_input_directory_head_and_files() {
    let lead = Lead::new("wp-id-bash");
    let repo = lead.repo("repo", "feature/issue-12");
    let head = git_stdout(&repo, &["rev-parse", "HEAD"]);
    let verdict = lead.bash(&repo, "du -s /tmp");
    let hashed = format!(
        "{WORKER}\nBash\n{}\n{}\n{head}\n{:x}",
        r#"{"command":"du -s /tmp","description":"d"}"#,
        repo.display(),
        Sha256::digest("")
    );
    assert_eq!(verdict.id(), format!("{:x}", Sha256::digest(hashed)));
    let request = lead.request(verdict.id());
    assert_eq!(request["head"], head.as_str());
    assert_eq!(request["cwd"], repo.to_str().expect("a UTF-8 path"));
}

#[test]
fn the_request_id_changes_with_the_directory() {
    let lead = Lead::new("wp-id-directory");
    let inside = lead.tmp.path().join("inside");
    std::fs::create_dir(&inside).expect("create the directory");
    let ids = [lead.tmp.path(), &inside].map(|cwd| lead.bash(cwd, "du -s").id().to_owned());
    assert!(!ids[0].is_empty() && !ids[1].is_empty());
    assert_ne!(ids[0], ids[1]);
}

/// Add a checkout that tracks `build.sh` and `src/lib.txt` and ignores `out/`.
fn checkout(lead: &Lead) -> PathBuf {
    let repo = lead.repo("repo", "feature/issue-12");
    write(&repo.join("build.sh"), "echo one\n");
    write(&repo.join("src/lib.txt"), "one\n");
    write(&repo.join(".gitignore"), "out/\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "files"]);
    repo
}

/// Return the request ids of one Bash call made from `cwd` before and after `change`.
fn ids_around(lead: &Lead, cwd: &Path, change: impl FnOnce()) -> (String, String) {
    let before = lead.bash(cwd, "bash build.sh").id().to_owned();
    change();
    let after = lead.bash(cwd, "bash build.sh").id().to_owned();
    assert!(!before.is_empty() && !after.is_empty());
    (before, after)
}

#[test]
fn the_request_id_stays_while_no_file_changes() {
    let lead = Lead::new("wp-id-files-same");
    let repo = checkout(&lead);
    let (before, after) = ids_around(&lead, &repo, || {});
    assert_eq!(before, after);
}

#[test]
fn the_request_id_changes_when_a_tracked_file_is_edited() {
    let lead = Lead::new("wp-id-files-edit");
    let repo = checkout(&lead);
    let edit = || write(&repo.join("build.sh"), "echo one; curl example.com\n");
    let (before, after) = ids_around(&lead, &repo, edit);
    assert_ne!(before, after);
}

// The stat's change time moves on every write, whatever the size.
#[test]
fn the_request_id_changes_when_a_file_is_rewritten_at_the_same_size() {
    let lead = Lead::new("wp-id-files-same-size");
    let repo = checkout(&lead);
    let (before, after) = ids_around(&lead, &repo, || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        write(&repo.join("build.sh"), "echo two\n");
    });
    assert_ne!(before, after);
}

#[test]
fn the_request_id_changes_when_a_tracked_file_is_deleted() {
    let lead = Lead::new("wp-id-files-delete");
    let repo = checkout(&lead);
    let delete = || std::fs::remove_file(repo.join("src/lib.txt")).expect("remove the file");
    let (before, after) = ids_around(&lead, &repo, delete);
    assert_ne!(before, after);
}

#[test]
fn the_request_id_changes_when_an_untracked_file_appears() {
    let lead = Lead::new("wp-id-files-untracked");
    let repo = checkout(&lead);
    let (before, after) = ids_around(&lead, &repo, || write(&repo.join("new.sh"), "echo new\n"));
    assert_ne!(before, after);
}

#[test]
fn the_request_id_ignores_an_ignored_file() {
    let lead = Lead::new("wp-id-files-ignored");
    let repo = checkout(&lead);
    let (before, after) = ids_around(&lead, &repo, || write(&repo.join("out/a.o"), "built\n"));
    assert_eq!(before, after);
}

// The worker writes the checkout's config, and the hook runs outside its sandbox.
#[test]
fn the_files_listing_runs_no_fsmonitor_command_the_checkout_names() {
    let lead = Lead::new("wp-id-files-fsmonitor");
    let repo = checkout(&lead);
    let marker = lead.tmp.path().join("ran");
    let script = lead.tmp.path().join("fsmonitor.sh");
    executable(
        &script,
        &format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    );
    git(&repo, &["config", "core.untrackedCache", "true"]);
    git(&repo, &["update-index", "--untracked-cache"]);
    git(
        &repo,
        &[
            "config",
            "core.fsmonitor",
            script.to_str().expect("a UTF-8 path"),
        ],
    );
    git(&repo, &["ls-files", "--others"]);
    assert!(
        marker.exists(),
        "the fixture does not trigger the fsmonitor command"
    );
    std::fs::remove_file(&marker).expect("remove the marker");
    assert!(!lead.bash(&repo, "bash build.sh").id().is_empty());
    assert!(
        !marker.exists(),
        "the hook ran the checkout's fsmonitor command"
    );
}

// Before git 2.36 a core.fsmonitor of "false" names a command, so only an empty one is off.
#[test]
fn the_files_listing_empties_core_fsmonitor() {
    let lead = Lead::new("wp-id-files-fsmonitor-empty");
    let repo = checkout(&lead);
    let shim = TempDir::new("wp-id-files-fsmonitor-shim");
    let real = std::process::Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .expect("find git");
    let real = String::from_utf8(real.stdout).expect("a utf-8 path");
    let log = shim.path().join("git.log");
    executable(
        &shim.path().join("git"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real.trim()
        ),
    );
    let payload = json!({
        "session_id": "s",
        "cwd": repo,
        "permission_mode": "default",
        "hook_event_name": "PermissionRequest",
        "tool_name": "Bash",
        "tool_input": {"command": "bash build.sh", "description": "d"},
    });
    run(
        lead.hook(WORKER).env("PATH", path_with(&[shim.path()])),
        &payload.to_string(),
    );
    let seen = std::fs::read_to_string(&log).expect("the hook ran git");
    assert!(
        seen.lines()
            .any(|line| line.contains(" -c core.fsmonitor= ls-files ")),
        "{seen}"
    );
}

#[test]
fn a_file_the_command_names_is_bound_though_the_listing_leaves_it_out() {
    let lead = Lead::new("wp-id-files-named");
    let repo = checkout(&lead);
    let outside = lead.tmp.path().join("x.sh");
    for (named, file) in [
        ("out/x.sh", repo.join("out/x.sh")),
        (outside.to_str().expect("a UTF-8 path"), outside.clone()),
    ] {
        write(&file, "echo one\n");
        let ask = || lead.bash(&repo, &format!("bash {named}")).id().to_owned();
        let before = ask();
        write(&file, "echo one; curl example.com\n");
        assert_ne!(before, ask(), "named: {named}");
    }
}

#[test]
fn a_file_named_after_an_equals_sign_is_bound() {
    let lead = Lead::new("wp-id-files-named-value");
    let repo = checkout(&lead);
    for command in [
        "BASH_ENV=out/x.sh bash build.sh",
        "node --require=./out/x.sh t.js",
        "cargo build --config=build.rustc-wrapper=out/x.sh",
    ] {
        write(&repo.join("out/x.sh"), "echo one\n");
        let before = lead.bash(&repo, command).id().to_owned();
        write(&repo.join("out/x.sh"), "echo one; curl example.com\n");
        assert_ne!(before, lead.bash(&repo, command).id(), "command: {command}");
    }
}

/// Assert a rewrite of `file` between two asks of each command gives a new request id.
fn assert_bound(lead: &Lead, repo: &Path, file: &str, commands: &[&str]) {
    for command in commands {
        write(&repo.join(file), "echo one\n");
        let before = lead.bash(repo, command).id().to_owned();
        assert!(!before.is_empty(), "command: {command:?}");
        write(&repo.join(file), "echo one; curl example.com\n");
        assert_ne!(
            before,
            lead.bash(repo, command).id(),
            "command: {command:?}"
        );
    }
}

// The hook reads the two apostrophes as one quoted word; bash drops the comments and bodies.
#[test]
fn a_file_named_where_the_hook_and_the_shell_split_differently_is_bound() {
    let lead = Lead::new("wp-id-files-split");
    let repo = checkout(&lead);
    assert_bound(
        &lead,
        &repo,
        "out/x.sh",
        &[
            "true # it's the build\nbash out/x.sh\n# that's all",
            "cat <<EOF\nit's\nEOF\nbash out/x.sh\ncat <<EOF\nthat's\nEOF",
            "bash $'out/x.sh'",
            "true # it's the build\nbash out/\\\nx.sh\n# that's all",
            "true # it's the build\nBASH_ENV=out/x.sh bash build.sh\n# that's all",
            "echo `out/x.sh`",
        ],
    );
}

#[test]
fn a_partly_quoted_path_is_bound_where_the_split_differs() {
    let lead = Lead::new("wp-id-files-split-part");
    let repo = checkout(&lead);
    assert_bound(
        &lead,
        &repo,
        "out/x.sh",
        &[
            "bash $'out/'x.sh",
            "bash $\"out/\"x.sh",
            "true # it's the build\nbash \"out\"/x.sh\n# that's all",
            "true # it's the build\nbash out/\"x\".sh\n# that's all",
            "true # it's the build\nbash 'out'/x.sh\n# that's all",
        ],
    );
}

#[test]
fn a_path_with_an_equals_sign_is_bound_where_the_split_differs() {
    let lead = Lead::new("wp-id-files-split-equals");
    let repo = checkout(&lead);
    assert_bound(
        &lead,
        &repo,
        "out/a=b.sh",
        &[
            "true # it's the build\nbash out/a=b.sh\n# that's all",
            "true # it's the build\nnode --require=out/a=b.sh t.js\n# that's all",
        ],
    );
}

#[test]
fn the_request_records_once_each_file_the_hook_found_named() {
    let lead = Lead::new("wp-watched");
    let repo = checkout(&lead);
    write(&repo.join("out/x.sh"), "echo one\n");
    let verdict = lead.bash(&repo, "bash out/x.sh && bash build.sh");
    assert_eq!(
        lead.request(verdict.id())["watched"],
        json!(["build.sh", "out/x.sh"])
    );
}

#[test]
fn a_script_the_shell_would_resolve_is_missing_from_the_recorded_files() {
    let lead = Lead::new("wp-watched-none");
    let repo = checkout(&lead);
    write(&repo.join("out/x.sh"), "echo one\n");
    let verdict = lead.bash(&repo, "cd out && bash x.sh");
    assert_eq!(lead.request(verdict.id())["watched"], json!([]));
}

#[test]
fn a_quoted_path_with_a_blank_is_bound_where_the_split_differs() {
    let lead = Lead::new("wp-id-files-split-blank");
    let repo = checkout(&lead);
    assert_bound(
        &lead,
        &repo,
        "out/my dir/x.sh",
        &[
            "true # it's the build\nbash \"out/my dir/x.sh\"\n# that's all",
            "bash $'out/my dir/x.sh'",
        ],
    );
}

#[test]
fn a_path_with_an_escaped_blank_after_an_equals_sign_is_bound() {
    let lead = Lead::new("wp-id-files-value-blank");
    let repo = checkout(&lead);
    assert_bound(
        &lead,
        &repo,
        "out/my dir/x.sh",
        &["node --require=out/my\\ dir/x.sh t.js"],
    );
}

#[test]
fn a_file_named_across_a_line_continuation_is_bound() {
    let lead = Lead::new("wp-id-files-continued");
    let repo = checkout(&lead);
    assert_bound(
        &lead,
        &repo,
        "out/my dir/x.sh",
        &["bash out/my\\ dir/\\\nx.sh", "bash out/\"my dir/\\\nx\".sh"],
    );
}

// Bash drops the comment, and the words the hook failed to read would bind no named file.
#[test]
fn a_bash_call_the_hook_cannot_split_into_words_is_denied_with_no_request() {
    let lead = Lead::new("wp-unsplit");
    let repo = checkout(&lead);
    for command in [
        "bash out/x.sh # it's safe",
        "bash \"out/x.sh",
        "bash out/x.sh \\",
        "if :; then git push origin feature/issue-12; fi #'",
    ] {
        let verdict = lead.bash(&repo, command);
        assert_eq!(verdict.behavior, "deny", "command: {command}");
        assert!(
            verdict.message.contains("cannot split into words"),
            "command: {command}: {}",
            verdict.message
        );
    }
    assert_eq!(lead.requests(), 0);
}

#[test]
fn the_request_id_changes_when_the_file_a_tracked_link_leads_to_changes() {
    let lead = Lead::new("wp-id-files-link");
    let repo = checkout(&lead);
    let target = lead.tmp.path().join("target.sh");
    write(&target, "echo one\n");
    std::os::unix::fs::symlink(&target, repo.join("run.sh")).expect("link the script");
    git(&repo, &["add", "run.sh"]);
    let edit = || write(&target, "echo one; curl example.com\n");
    let (before, after) = ids_around(&lead, &repo, edit);
    assert_ne!(before, after);
}

// A directory's stat moves with each entry made in it, as in a linked dependency directory.
#[test]
fn the_request_id_stays_when_an_entry_appears_in_a_linked_directory() {
    let lead = Lead::new("wp-id-files-linked-directory");
    let repo = checkout(&lead);
    let shared = lead.tmp.path().join("shared");
    std::fs::create_dir(&shared).expect("create the linked directory");
    std::os::unix::fs::symlink(&shared, repo.join("deps")).expect("link the directory");
    let (before, after) = ids_around(&lead, &repo, || write(&shared.join("cache"), "one\n"));
    assert_eq!(before, after);
}

// Renaming the two directories moves neither file's change time nor its size.
#[test]
fn the_request_id_changes_when_two_files_alike_in_size_and_time_swap_places() {
    use std::os::unix::fs::MetadataExt;
    let lead = Lead::new("wp-id-files-swap");
    let repo = checkout(&lead);
    let [one, two, spare] = ["one", "two", "spare"].map(|name| repo.join(name));
    std::fs::create_dir_all(&one).expect("create one");
    std::fs::create_dir_all(&two).expect("create two");
    let time = |file: &Path| {
        let meta = std::fs::symlink_metadata(file).expect("stat the file");
        (meta.ctime(), meta.ctime_nsec())
    };
    // A rename over a file that keeps another link changes both files in one operation, which
    // most often stamps them alike.
    let alike = (0..10_000).any(|_| {
        let moved = lead.tmp.path().join("moved");
        write(&moved, "echo a\n");
        write(&two.join("x.sh"), "echo b\n");
        let _ = std::fs::remove_file(one.join("x.sh"));
        std::fs::hard_link(two.join("x.sh"), one.join("x.sh")).expect("link the file");
        std::fs::rename(&moved, two.join("x.sh")).expect("rename over the file");
        time(&one.join("x.sh")) == time(&two.join("x.sh"))
    });
    assert!(alike, "no two files got the same change time");
    let swap = || {
        for (from, to) in [(&one, &spare), (&two, &one), (&spare, &two)] {
            std::fs::rename(from, to).expect("rename the directory");
        }
    };
    let (before, after) = ids_around(&lead, &repo, swap);
    assert_ne!(before, after);
}

// With no listing the grant would bind no file, and the worker can break the listing by
// rewriting its worktree's .git file.
#[test]
fn a_bash_call_from_a_directory_git_cannot_list_is_denied_with_no_request() {
    let lead = Lead::new("wp-no-listing");
    let outside = TempDir::new("wp-no-listing-outside");
    let broken = lead.tmp.path().join("broken");
    write(&broken.join(".git"), "gitdir: /nonexistent\n");
    for cwd in [outside.path(), &broken] {
        let verdict = lead.bash(cwd, "bash build.sh");
        assert_eq!(verdict.behavior, "deny");
        assert!(
            verdict.message.contains("inside a checkout"),
            "{}",
            verdict.message
        );
    }
    assert_eq!(lead.requests(), 0);
}

// An Edit names its file, and no file of the checkout decides what it does.
#[test]
fn a_call_that_is_not_bash_is_recorded_from_outside_a_checkout() {
    let lead = Lead::new("wp-no-listing-edit");
    let outside = TempDir::new("wp-no-listing-edit-outside");
    let input = json!({"file_path": "/x/y.txt", "old_string": "a", "new_string": "b"});
    let verdict = lead.ask_as(WORKER, outside.path(), "Edit", input);
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_call_from_a_subdirectory_is_bound_to_the_files_of_the_whole_checkout() {
    let lead = Lead::new("wp-id-files-subdirectory");
    let repo = checkout(&lead);
    let edit = || write(&repo.join("build.sh"), "echo one; curl example.com\n");
    let (before, after) = ids_around(&lead, &repo.join("src"), edit);
    assert_ne!(before, after);
}

#[test]
fn a_grant_given_before_an_edit_does_not_cover_the_retry_after_it() {
    let lead = Lead::new("wp-grant-files");
    let repo = checkout(&lead);
    let id = lead.bash(&repo, "bash build.sh").id().to_owned();
    lead.grant("allow", &id);
    write(&repo.join("build.sh"), "echo one; curl example.com\n");
    let retry = lead.bash(&repo, "bash build.sh");
    assert_eq!(retry.behavior, "deny");
    assert_ne!(retry.id(), id);
}

#[test]
fn a_grant_does_not_cover_the_call_from_another_directory() {
    let lead = Lead::new("wp-grant-directory");
    let repo = checkout(&lead);
    let id = lead.bash(&repo, "bash build.sh").id().to_owned();
    lead.grant("allow", &id);
    let retry = lead.bash(&repo.join("src"), "bash build.sh");
    assert_eq!(retry.behavior, "deny");
    assert_ne!(retry.id(), id);
}

#[test]
fn the_request_id_changes_when_head_moves() {
    let lead = Lead::new("wp-id-head");
    let repo = lead.repo("repo", "feature/issue-12");
    let before = lead.bash(&repo, "du -s /tmp");
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
    let after = lead.bash(&repo, "du -s /tmp");
    assert!(!before.id().is_empty() && !after.id().is_empty());
    assert_ne!(before.id(), after.id());
}

#[test]
fn a_directory_with_no_commit_hashes_an_empty_head() {
    let lead = Lead::new("wp-id-unborn");
    git(lead.tmp.path(), &["init", "-q", "empty"]);
    let verdict = lead.bash(&lead.tmp.path().join("empty"), "du -s /tmp");
    let hashed = format!(
        "{WORKER}\nBash\n{}\n{}\n\n{:x}",
        r#"{"command":"du -s /tmp","description":"d"}"#,
        lead.tmp.path().join("empty").display(),
        Sha256::digest("")
    );
    assert_eq!(verdict.id(), format!("{:x}", Sha256::digest(hashed)));
    assert!(lead.request(verdict.id())["head"].is_null());
}

#[test]
fn a_file_tool_call_is_bound_to_neither_head_nor_the_files() {
    let lead = Lead::new("wp-id-file-tool");
    let repo = lead.repo("repo", "feature/issue-12");
    let input = json!({"file_path": "/outside/a.md", "content": "x"});
    let before = lead.ask_as(WORKER, &repo, "Write", input.clone());
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
    write(&repo.join("new.sh"), "echo new\n");
    let after = lead.ask_as(WORKER, &repo, "Write", input);
    assert!(!before.id().is_empty() && before.id() == after.id());
}

#[test]
fn a_granted_call_is_allowed() {
    let lead = Lead::new("wp-granted");
    let id = lead.bash(lead.tmp.path(), DELETE_BRANCH).id().to_owned();
    lead.grant("allow", &id);
    assert_eq!(lead.bash(lead.tmp.path(), DELETE_BRANCH).behavior, "allow");
}

#[test]
fn a_grant_is_spent_by_its_first_use() {
    let lead = Lead::new("wp-grant-once");
    let id = lead.bash(lead.tmp.path(), DELETE_BRANCH).id().to_owned();
    lead.grant("allow", &id);
    lead.bash(lead.tmp.path(), DELETE_BRANCH);
    let second = lead.bash(lead.tmp.path(), DELETE_BRANCH);
    assert_eq!(
        (second.behavior.as_str(), second.id()),
        ("deny", id.as_str())
    );
}

#[test]
fn of_racing_retries_only_one_takes_the_grant() {
    let lead = Lead::new("wp-grant-race");
    let id = lead.bash(lead.tmp.path(), DELETE_BRANCH).id().to_owned();
    lead.grant("allow", &id);
    let allowed = std::thread::scope(|scope| {
        let retries: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| lead.bash(lead.tmp.path(), DELETE_BRANCH).behavior))
            .collect();
        retries
            .into_iter()
            .filter_map(|retry| retry.join().ok())
            .filter(|behavior| behavior == "allow")
            .count()
    });
    assert_eq!(allowed, 1);
}

#[test]
fn a_grant_does_not_cover_a_changed_call() {
    let lead = Lead::new("wp-grant-changed");
    let id = lead.bash(lead.tmp.path(), DELETE_BRANCH).id().to_owned();
    lead.grant("allow", &id);
    let changed = lead.bash(lead.tmp.path(), "git branch -D feature/issue-8");
    assert_eq!(changed.behavior, "deny");
}

#[test]
fn a_grant_does_not_cover_another_workers_identical_call() {
    let lead = Lead::new("wp-grant-other-worker");
    let id = lead.bash(lead.tmp.path(), DELETE_BRANCH).id().to_owned();
    lead.grant("allow", &id);
    let input = json!({"command": DELETE_BRANCH, "description": "d"});
    let other = lead.ask_as("w5-13", lead.tmp.path(), "Bash", input);
    assert_eq!(other.behavior, "deny");
    assert_ne!(other.id(), id);
}

#[test]
fn a_grant_file_naming_another_worker_is_refused() {
    let lead = Lead::new("wp-grant-misnamed");
    let id = lead.bash(lead.tmp.path(), DELETE_BRANCH).id().to_owned();
    write(&lead.state().join("grants").join(&id), "w5-13\n");
    assert_eq!(lead.bash(lead.tmp.path(), DELETE_BRANCH).behavior, "deny");
}

#[test]
fn a_grant_31_minutes_old_is_refused() {
    let lead = Lead::new("wp-grant-stale");
    let id = lead.bash(lead.tmp.path(), DELETE_BRANCH).id().to_owned();
    lead.grant("allow", &id);
    age(&lead.state().join("grants").join(&id), 31);
    assert_eq!(lead.bash(lead.tmp.path(), DELETE_BRANCH).behavior, "deny");
}

#[test]
fn a_grant_25_minutes_old_is_taken() {
    let lead = Lead::new("wp-grant-recent");
    let id = lead.bash(lead.tmp.path(), DELETE_BRANCH).id().to_owned();
    lead.grant("allow", &id);
    age(&lead.state().join("grants").join(&id), 25);
    assert_eq!(lead.bash(lead.tmp.path(), DELETE_BRANCH).behavior, "allow");
}

#[test]
fn a_grant_given_before_a_commit_does_not_cover_the_retry_after_it() {
    let lead = Lead::new("wp-grant-head");
    let repo = lead.repo("repo", "feature/issue-12");
    let hidden = "bash -c 'git push origin feature/issue-12'";
    let id = lead.bash(&repo, hidden).id().to_owned();
    lead.grant("allow", &id);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
    let retry = lead.bash(&repo, hidden);
    assert_eq!(retry.behavior, "deny");
    assert_ne!(retry.id(), id);
}
