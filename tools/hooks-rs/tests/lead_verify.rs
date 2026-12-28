mod common;

use common::{
    executable, find_git, forge_object, git, git_command, git_stdout, hook, run, write, Output,
    TempDir,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BRANCH: &str = "feature/issue-1";
const LEAD: (&str, &str) = ("Lead", "lead@own.example");
// The stubs log outside the checkout, which only an unsandboxed gate reaches: tests/sandbox.rs
// runs the gates contained.
const ENV: &str = "SOURCE_EXTENSIONS=\"ts\"\nINSTALL_CMD=\"stub install\"\nLINT_CMD=\"stub lint\"\nTYPECHECK_CMD=\"stub typecheck\"\nTEST_CMD=\"stub test\"\n";
// The `test` step also records what the checkout it runs in holds.
const STUB: &str = "#!/bin/bash
echo \"$1 ${GATE_LOCK_HELD:+locked }in $PWD\" >>\"$STUB_CALLS\"
if [ \"$1\" = test ]; then
  git rev-parse --path-format=absolute --git-common-dir >\"$STUB_CALLS.common\"
  ls >\"$STUB_CALLS.files\"
fi
# With STUB_MEET, the `test` step waits up to 60 s for a second run to reach it too.
if [ \"$1\" = test ] && [ -n \"${STUB_MEET:-}\" ]; then
  touch \"$STUB_MEET/$$\"
  for _ in $(seq 600); do [ \"$(ls \"$STUB_MEET\" | wc -l)\" -ge 2 ] && break; sleep 0.1; done
  [ \"$(ls \"$STUB_MEET\" | wc -l)\" -ge 2 ] || exit 1
fi
[ \"$1\" != \"${STUB_FAIL:-}\" ]
";
const CARGO: &str = "#!/bin/bash
echo \"cargo $1 ${GATE_LOCK_HELD:+locked }in $PWD to ${CARGO_TARGET_DIR:-nowhere}\" >>\"$STUB_CALLS\"
echo \"$*\" >>\"$STUB_CALLS.args\"
# With STUB_SAY, the step that fails prints it first.
[ \"cargo $1\" = \"${STUB_FAIL:-}\" ] && printf '%b\\n' \"${STUB_SAY:-}\"
[ \"cargo $1\" != \"${STUB_FAIL:-}\" ]
";

/// A checkout `main` on the trunk, and its worktree `.worktrees/issue-1` whose one commit
/// changes the hooks crate. Both hold an ignored file.
struct Fixture {
    tmp: TempDir,
    main: PathBuf,
    tree: PathBuf,
    work: PathBuf,
    base: String,
    head: String,
}

impl Fixture {
    fn new(test: &str) -> Fixture {
        let tmp = TempDir::new(test);
        let root = tmp.path().canonicalize().expect("resolve the temp dir");
        let (main, work) = (root.join("main"), root.join("work"));
        executable(&root.join("bin/stub"), STUB);
        executable(&root.join("bin/cargo"), CARGO);
        git(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&root, &["init", "-q", "-b", "main", "main"]);
        let url = root.join("origin.git").display().to_string();
        git(&main, &["remote", "add", "origin", &url]);
        write(&main.join(".gitignore"), ".worktrees/\n*.ignored\n");
        write(&main.join(".claude/project.env"), ENV);
        write(&main.join("tools/hooks-rs/Cargo.toml"), "[package]\n");
        write(&main.join("tools/hooks-rs/src/a.rs"), "fn a() {}\n");
        write(&main.join("tools/hooks-rs/build.rs"), "fn main() {}\n");
        write(&main.join("tools/hooks-rs/tests/t.rs"), "fn t() {}\n");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "a"]);
        git(&main, &["push", "-q", "origin", "main"]);
        let base = git_stdout(&main, &["rev-parse", "HEAD"]);
        let dir = ".worktrees/issue-1";
        git(&main, &["worktree", "add", "-q", "-b", BRANCH, dir]);
        let tree = main.join(dir);
        write(&tree.join("tools/hooks-rs/src/a.rs"), "fn b() {}\n");
        write(&tree.join("a.ts"), "let a\n");
        write(&tree.join("dep.ignored"), "planted\n");
        write(&main.join("dep.ignored"), "planted\n");
        git(&tree, &["add", "-A"]);
        git(&tree, &["commit", "-qm", "b"]);
        let head = git_stdout(&tree, &["rev-parse", "HEAD"]);
        Fixture {
            tmp,
            main,
            tree,
            work,
            base,
            head,
        }
    }

    fn root(&self) -> PathBuf {
        self.tmp
            .path()
            .canonicalize()
            .expect("resolve the temp dir")
    }

    fn command(&self, dir: &Path, subcommand: &str, arg: &str) -> std::process::Command {
        let path = std::env::var("PATH").unwrap_or_default();
        let mut command = hook(subcommand);
        command
            .arg(arg)
            .current_dir(dir)
            .env(
                "PATH",
                format!("{}:{path}", self.root().join("bin").display()),
            )
            .env("STUB_CALLS", self.root().join("calls"))
            .env("AGENT_WORK", &self.work)
            .env("VERIFY_SANDBOX", "off");
        command
    }

    fn verify(&self, arg: &str, stub: &[(&str, &str)]) -> Output {
        let mut command = self.command(&self.main, "verify", arg);
        run(command.envs(stub.iter().copied()), "")
    }

    fn calls(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.root().join("calls")).unwrap_or_default();
        calls.lines().map(String::from).collect()
    }

    fn ran_the_crate_tests(&self) -> bool {
        self.calls()
            .iter()
            .any(|call| call.starts_with("cargo test "))
    }

    fn stamps(&self) -> String {
        fs::read_to_string(self.work.join("stamps")).unwrap_or_default()
    }

    fn checkout(&self) -> PathBuf {
        self.work.join("verify/tree")
    }

    /// Assert no gate ran and nothing was stamped, by the lead or in either git directory.
    fn assert_refused(&self, out: &Output, reason: &str) {
        assert_eq!(out.code, 2, "{}", out.text());
        assert!(
            out.stderr.contains(reason),
            "want {reason:?}: {}",
            out.stderr
        );
        assert_eq!(self.calls(), Vec::<String>::new());
        assert_eq!(self.stamps(), "");
        self.assert_no_worktree_stamp();
    }

    fn assert_no_worktree_stamp(&self) {
        for stamp in [".git/verify-stamp", ".git/worktrees/issue-1/verify-stamp"] {
            assert!(!self.main.join(stamp).exists(), "{stamp} was written");
        }
    }
}

#[test]
fn audits_a_head_in_one_verdict_line() {
    let fixture = Fixture::new("lead-audit");
    let out = run(&mut fixture.command(&fixture.main, "audit", BRANCH), "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(out.stdout, format!("AUDIT ok {}\n", fixture.head));

    // A listed name is a hit by its place, whatever its case; the matched line is not printed.
    let terms = fixture.root().join("terms");
    write(&terms, "\nLET\n");
    let mut command = fixture.command(&fixture.main, "audit", BRANCH);
    let out = run(command.arg("--terms").arg(&terms), "");
    assert_eq!(out.code, 1, "{}", out.text());
    // The net diff and the one commit that makes it both hit.
    let id = &fixture.head[..7];
    assert_eq!(
        out.stdout,
        format!("AUDIT hit term LET commit {id} filename:1:1\nAUDIT hit term LET filename:1:1\n")
    );

    // PR text is read as a commit message is: a real address hits, the attribution trailer
    // does not, and a link is refused rather than followed.
    let body = fixture.root().join("pr.md");
    write(
        &body,
        "Co-Authored-By: Claude <noreply@anthropic.com>\nask me@example.org\n",
    );
    let mut command = fixture.command(&fixture.main, "audit", BRANCH);
    let out = run(command.arg("--text").arg(&body), "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(
        out.stdout,
        format!("AUDIT hit email {}:2\n", body.display())
    );
    let link = fixture.root().join("pr-link.md");
    std::os::unix::fs::symlink(&body, &link).expect("plant the link");
    let mut command = fixture.command(&fixture.main, "audit", BRANCH);
    let out = run(command.arg("--text").arg(&link), "");
    assert_eq!(out.code, 2, "{}", out.text());
}

/// Commit in the worktree as author `who` and committer `by`, under the message `message`.
fn commit_as(fixture: &Fixture, who: (&str, &str), by: (&str, &str), message: &str) -> String {
    let mut command = git_command(&fixture.tree);
    command
        .args(["commit", "-q", "--allow-empty", "-m", message])
        .env("GIT_AUTHOR_NAME", who.0)
        .env("GIT_AUTHOR_EMAIL", who.1)
        .env("GIT_COMMITTER_NAME", by.0)
        .env("GIT_COMMITTER_EMAIL", by.1);
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    git_stdout(&fixture.tree, &["rev-parse", "--short", "HEAD"])
}

#[test]
fn audits_the_messages_and_identities_of_a_head() {
    let fixture = Fixture::new("lead-audit-commits");
    git(&fixture.main, &["config", "user.name", "Lead"]);
    git(&fixture.main, &["config", "user.email", "lead@own.example"]);
    // The lead's own identity and a clean message pass.
    commit_as(&fixture, LEAD, LEAD, "clean");
    let out = run(&mut fixture.command(&fixture.main, "audit", BRANCH), "");
    assert_eq!(out.code, 0, "{}", out.text());

    // A foreign author is a hit by its place, and so is an address in a message: neither is
    // printed.
    let id = commit_as(
        &fixture,
        ("Eve", "eve@foreign.example"),
        LEAD,
        "reach me@example.org",
    );
    let out = run(&mut fixture.command(&fixture.main, "audit", BRANCH), "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(
        out.stdout,
        format!("AUDIT hit email commit {id} author:1\nAUDIT hit email commit {id}:1\n")
    );
}

#[test]
fn audits_the_committer_of_a_commit() {
    let fixture = Fixture::new("lead-audit-committer");
    git(&fixture.main, &["config", "user.name", "Lead"]);
    git(&fixture.main, &["config", "user.email", "lead@own.example"]);
    let id = commit_as(&fixture, LEAD, ("Eve", "eve@foreign.example"), "clean");
    let out = run(&mut fixture.command(&fixture.main, "audit", BRANCH), "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(
        out.stdout,
        format!("AUDIT hit email commit {id} committer:1\n")
    );
}

/// Stage everything in the worktree and commit it as the lead, returning the short id.
fn commit_all(fixture: &Fixture, message: &str) -> String {
    git(&fixture.tree, &["add", "-A"]);
    git(&fixture.tree, &["commit", "-qm", message]);
    git_stdout(&fixture.tree, &["rev-parse", "--short", "HEAD"])
}

fn own_identity(fixture: &Fixture) {
    git(&fixture.main, &["config", "user.name", "t"]);
    git(&fixture.main, &["config", "user.email", "t@t"]);
}

fn audit_head(fixture: &Fixture) -> Output {
    run(&mut fixture.command(&fixture.main, "audit", BRANCH), "")
}

#[test]
fn audits_each_commit_not_only_the_net_diff() {
    let fixture = Fixture::new("lead-audit-each");
    own_identity(&fixture);
    // A token added by one commit and removed by the next is no part of the net diff.
    write(
        &fixture.tree.join("k.txt"),
        &format!("ghp_{}\n", "A".repeat(36)),
    );
    let id = commit_all(&fixture, "add");
    git(&fixture.tree, &["rm", "-q", "k.txt"]);
    commit_all(&fixture, "remove");
    let out = audit_head(&fixture);
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(
        out.stdout,
        format!("AUDIT hit token commit {id} filename:1:1\n")
    );
}

#[test]
fn audits_an_evil_merge_a_later_commit_undoes() {
    let fixture = Fixture::new("lead-audit-merge");
    own_identity(&fixture);
    git(
        &fixture.tree,
        &["checkout", "-q", "-b", "side", &fixture.base],
    );
    write(&fixture.tree.join("g.txt"), "side\n");
    commit_all(&fixture, "side");
    git(&fixture.tree, &["checkout", "-q", BRANCH]);
    git(
        &fixture.tree,
        &["merge", "-q", "--no-ff", "--no-commit", "side"],
    );
    write(&fixture.tree.join("evil.txt"), "me@example.org\n");
    let id = commit_all(&fixture, "merge");
    git(&fixture.tree, &["rm", "-q", "evil.txt"]);
    commit_all(&fixture, "undo");
    let out = audit_head(&fixture);
    assert_eq!(out.code, 1, "{}", out.text());
    // The exact place pins `remerge`: a default combined diff reads it at another one.
    assert_eq!(
        out.stdout,
        format!("AUDIT hit email commit {id} filename:1:1\n")
    );
}

#[test]
fn reads_a_submodule_as_its_short_form_whatever_diff_submodule_says() {
    let fixture = Fixture::new("lead-audit-submodule");
    own_identity(&fixture);
    let sha = "0123456789abcdef0123456789abcdef01234567";
    git(
        &fixture.tree,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sha},sub"),
        ],
    );
    git(&fixture.tree, &["commit", "-qm", "gitlink"]);
    let id = git_stdout(&fixture.tree, &["rev-parse", "--short", "HEAD"]);
    let config = fixture.root().join("gitconfig");
    write(&config, "[diff]\n\tsubmodule = log\n");
    let terms = fixture.root().join("terms");
    write(&terms, &format!("{sha}\n"));
    let mut command = fixture.command(&fixture.main, "audit", BRANCH);
    command.env("GIT_CONFIG_GLOBAL", &config);
    let out = run(command.arg("--terms").arg(&terms), "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stdout
            .contains(&format!("AUDIT hit term {sha} commit {id} filename:1:1")),
        "{}",
        out.text()
    );
}

#[test]
fn audits_an_extra_header_of_a_raw_commit() {
    let fixture = Fixture::new("lead-audit-raw");
    own_identity(&fixture);
    let (tree, parent) = (
        git_stdout(&fixture.tree, &["rev-parse", "HEAD^{tree}"]),
        fixture.head.clone(),
    );
    // An extra header after `committer`, which `git log` prints under no placeholder. A NUL in
    // the message never gets this far (the store's fsck refuses it), so a unit test reads it.
    let raw = format!(
        "tree {tree}\nparent {parent}\nauthor t <t@t> 1 +0000\ncommitter t <t@t> 1 +0000\n\
         x-note me@example.org\n\nsubject\nme@example.org\n"
    );
    let mut command = git_command(&fixture.tree);
    command.args([
        "hash-object",
        "-t",
        "commit",
        "-w",
        "--literally",
        "--stdin",
    ]);
    let made = run(&mut command, &raw);
    assert_eq!(made.code, 0, "{}", made.text());
    let id = made.stdout.trim();
    git(&fixture.tree, &["reset", "-q", "--hard", id]);
    let out = audit_head(&fixture);
    let short = &id[..7];
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(
        out.stdout,
        format!("AUDIT hit email commit {short} header:5\nAUDIT hit email commit {short}:2\n")
    );
}

#[test]
fn refuses_a_malformed_audit_call_rather_than_read_a_flag_as_text() {
    let fixture = Fixture::new("lead-audit-usage");
    let terms = fixture.root().join("terms");
    write(&terms, "LET\n");
    for args in [
        vec!["--bogus", terms.to_str().expect("a path")],
        vec!["--terms"],
        vec![terms.to_str().expect("a path")],
    ] {
        let mut command = fixture.command(&fixture.main, "audit", BRANCH);
        let out = run(command.args(&args), "");
        assert_eq!(out.code, 2, "{args:?}: {}", out.text());
        assert!(!out.stdout.contains("AUDIT"), "{}", out.text());
    }
    let mut command = hook("audit");
    command
        .current_dir(&fixture.main)
        .env("AGENT_WORK", &fixture.work);
    let out = run(&mut command, "");
    assert_eq!(out.code, 2, "{}", out.text());
}

#[test]
fn audits_a_signed_head_whatever_the_users_signature_setting() {
    let fixture = Fixture::new("lead-audit-signed");
    git(&fixture.main, &["config", "user.name", "Lead"]);
    git(&fixture.main, &["config", "user.email", "lead@own.example"]);
    let key = fixture.root().join("key");
    let made = run(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key),
        "",
    );
    assert_eq!(made.code, 0, "{}", made.text());
    let mut sign = git_command(&fixture.tree);
    sign.args(["-c", "gpg.format=ssh", "-c"])
        .arg(format!("user.signingkey={}.pub", key.display()))
        .args(["commit", "-q", "--allow-empty", "-S", "-m", "clean"])
        .env("GIT_AUTHOR_NAME", "Lead")
        .env("GIT_AUTHOR_EMAIL", "lead@own.example")
        .env("GIT_COMMITTER_NAME", "Lead")
        .env("GIT_COMMITTER_EMAIL", "lead@own.example");
    let signed = run(&mut sign, "");
    assert_eq!(signed.code, 0, "{}", signed.text());
    // The user's own config, which shows each signature's check before its commit's record.
    let config = fixture.root().join("gitconfig");
    write(
        &config,
        &format!(
            "[log]\n\tshowSignature = true\n[gpg]\n\tformat = ssh\n[gpg \"ssh\"]\n\tallowedSignersFile = {}\n",
            fixture.root().join("signers").display()
        ),
    );
    write(
        &fixture.root().join("signers"),
        &format!(
            "lead@own.example {}",
            std::fs::read_to_string(format!("{}.pub", key.display())).expect("public key")
        ),
    );
    let mut command = fixture.command(&fixture.main, "audit", BRANCH);
    command.env("GIT_CONFIG_GLOBAL", &config);
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.starts_with("AUDIT ok "), "{}", out.text());
}

#[test]
fn a_binary_file_a_later_commit_deletes_is_no_hit_in_that_commit() {
    let fixture = Fixture::new("lead-audit-deleted-binary");
    own_identity(&fixture);
    fs::write(fixture.tree.join("blob"), [0u8, 159, 146, 150]).expect("write a binary");
    let added = commit_all(&fixture, "add");
    git(&fixture.tree, &["rm", "-q", "blob"]);
    commit_all(&fixture, "remove");
    let out = audit_head(&fixture);
    // Only the commit that adds it holds a binary file.
    assert_eq!(out.stdout.matches("binary").count(), 1, "{}", out.text());
    assert!(out.stdout.contains(&added), "{}", out.text());
}

#[test]
fn audits_the_name_of_an_added_empty_file() {
    let fixture = Fixture::new("lead-audit-empty");
    write(&fixture.tree.join("acme/.keep"), "");
    git(&fixture.tree, &["add", "acme/.keep"]);
    git(&fixture.tree, &["commit", "-qm", "keep"]);
    let id = git_stdout(&fixture.tree, &["rev-parse", "--short", "HEAD"]);
    let terms = fixture.root().join("terms");
    write(&terms, "Acme\n");
    let mut command = fixture.command(&fixture.main, "audit", BRANCH);
    let out = run(command.arg("--terms").arg(&terms), "");
    assert_eq!(out.code, 1, "{}", out.text());
    // Its commit's own listing reads it too: the file is the first of that commit.
    assert_eq!(
        out.stdout,
        format!("AUDIT hit term Acme commit {id} filename:1\nAUDIT hit term Acme filename:2\n")
    );
}

#[test]
fn writes_no_log_through_a_linked_logs_directory() {
    let fixture = Fixture::new("lead-logs-link");
    let elsewhere = fixture.root().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("make the folder");
    fs::create_dir_all(&fixture.work).expect("make the state directory");
    std::os::unix::fs::symlink(&elsewhere, fixture.work.join("logs")).expect("plant the link");
    let out = fixture.verify(&fixture.head, &[]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(
        out.stderr.contains("cannot write the log"),
        "{}",
        out.stderr
    );
    assert_eq!(fs::read_dir(&elsewhere).expect("folder").count(), 0);
}

#[test]
fn truncates_no_file_the_log_shares_with_another_name() {
    let fixture = Fixture::new("lead-log-hardlink");
    let victim = fixture.root().join("victim");
    write(&victim, "keep\n");
    let log = fixture
        .work
        .join(format!("logs/verify-{}.log", &fixture.head[..7]));
    fs::create_dir_all(log.parent().expect("a directory")).expect("make logs");
    fs::hard_link(&victim, &log).expect("plant the hard link");
    let out = fixture.verify(&fixture.head, &[]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(
        out.stderr.contains("cannot write the log"),
        "{}",
        out.stderr
    );
    assert_eq!(fs::read_to_string(&victim).expect("victim"), "keep\n");
}

#[test]
fn follows_no_link_planted_at_the_log() {
    let fixture = Fixture::new("lead-log-link");
    let victim = fixture.root().join("victim");
    write(&victim, "keep\n");
    let log = fixture
        .work
        .join(format!("logs/verify-{}.log", &fixture.head[..7]));
    fs::create_dir_all(log.parent().expect("a directory")).expect("make logs");
    std::os::unix::fs::symlink(&victim, &log).expect("plant the link");
    let out = fixture.verify(&fixture.head, &[]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(
        out.stderr.contains("cannot write the log"),
        "{}",
        out.stderr
    );
    assert_eq!(fs::read_to_string(&victim).expect("victim"), "keep\n");
}

#[test]
fn verifies_the_head_in_a_checkout_of_the_lead_s_store() {
    let fixture = Fixture::new("lead-green");
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    // Only the verdict and the log's path: the gates' own output stays in the log.
    let log = fixture
        .work
        .join(format!("logs/verify-{}.log", &fixture.head[..7]));
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{}", out.stdout);
    assert!(lines[0].starts_with("verify: tree "), "{}", out.stdout);
    assert_eq!(lines[1], format!("log: {}", log.display()));
    assert!(fs::read_to_string(&log)
        .expect("the log")
        .contains("is green."));

    let checkout = fixture.checkout().display().to_string();
    let target = fixture.work.join("verify/target").display().to_string();
    let step = |name: &str| format!("{name} locked in {checkout}");
    let cargo =
        |gate: &str| format!("cargo {gate} locked in {checkout}/tools/hooks-rs to {target}");
    assert_eq!(
        fixture.calls(),
        [
            step("install"),
            step("lint"),
            cargo("fmt"),
            cargo("clippy"),
            cargo("test"),
            step("typecheck"),
            step("test"),
        ]
    );
    let common = fs::read_to_string(fixture.root().join("calls.common")).expect("the common dir");
    assert_eq!(
        common.trim_end(),
        fixture.work.join("store.git").display().to_string()
    );
    let files = fs::read_to_string(fixture.root().join("calls.files")).expect("the listing");
    assert!(files.contains("a.ts"), "{files}");
    assert!(!files.contains("dep.ignored"), "{files}");

    let tree = git_stdout(&fixture.tree, &["rev-parse", "HEAD^{tree}"]);
    let stamps = fixture.stamps();
    assert!(stamps.starts_with(&format!("{tree} ")), "{stamps}");
    assert!(
        stamps.ends_with(&format!(" {}\n", fixture.head)),
        "{stamps}"
    );
    fixture.assert_no_worktree_stamp();
    assert!(fixture.checkout().join("a.ts").exists());

    // The checkout's path serves again.
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.stamps().lines().count(), 2);
}

/// Commit `files` on the fixture's branch and return the new head.
fn commit_files(fixture: &Fixture, files: &[(&str, &str)]) -> String {
    for (path, text) in files {
        write(&fixture.tree.join(path), text);
    }
    git(&fixture.tree, &["add", "-A"]);
    git(&fixture.tree, &["commit", "-qm", "next"]);
    git_stdout(&fixture.tree, &["rev-parse", "HEAD"])
}

/// A fixture whose head is verified green, and its next head with `files` added, verified again:
/// the second run's output, with the calls of that run alone left to read.
fn second_verify(test: &str, files: &[(&str, &str)]) -> (Fixture, Output, String) {
    let fixture = Fixture::new(test);
    let first = fixture.verify(&fixture.head, &[]);
    assert_eq!(first.code, 0, "{}", first.text());
    let _ = fs::remove_file(fixture.root().join("calls"));
    let head = commit_files(&fixture, files);
    let out = fixture.verify(&head, &[]);
    (fixture, out, head)
}

fn log_of(fixture: &Fixture, head: &str) -> String {
    fs::read_to_string(fixture.work.join(format!("logs/verify-{}.log", &head[..7])))
        .expect("the log")
}

#[test]
fn skips_the_crate_gates_for_docs_alone_on_a_tree_the_lead_stamped_green() {
    let (fixture, out, head) = second_verify(
        "lead-docs-skip",
        &[("docs/a.md", "text\n"), ("docs/how-to/b.md", "text\n")],
    );
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!fixture.ran_the_crate_tests(), "{:?}", fixture.calls());
    assert!(
        !fixture
            .calls()
            .iter()
            .any(|call| call.starts_with("cargo ")),
        "{:?}",
        fixture.calls()
    );
    let green = fixture
        .stamps()
        .lines()
        .next()
        .and_then(|line| line.split(' ').next().map(String::from))
        .expect("a stamped tree");
    assert!(
        log_of(&fixture, &head).contains(&format!(
            "crate gates skipped: only docs changed since green tree {green}."
        )),
        "{}",
        log_of(&fixture, &head)
    );
    // The skipped run is stamped as any green one, in the format pre-push reads.
    let tree = git_stdout(&fixture.tree, &["rev-parse", "HEAD^{tree}"]);
    let stamps = fixture.stamps();
    assert_eq!(stamps.lines().count(), 2, "{stamps}");
    assert!(
        stamps.ends_with(&format!(" {head}\n")) && stamps.contains(&format!("{tree} ")),
        "{stamps}"
    );
}

#[test]
fn runs_the_tooling_gates_when_the_crate_gates_are_skipped_for_docs() {
    let fixture = Fixture::new("lead-docs-skip-tooling");
    executable(
        &fixture.root().join("bin/pnpm"),
        "#!/bin/bash\necho \"pnpm $* in $(basename \"$PWD\")\" >>\"$STUB_CALLS\"\n",
    );
    let first = commit_files(&fixture, &[("tools/review/package.json", "{}\n")]);
    let out = fixture.verify(&first, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let _ = fs::remove_file(fixture.root().join("calls"));
    let head = commit_files(&fixture, &[("docs/how-to/use-the-ci-review.md", "text\n")]);
    let out = fixture.verify(&head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        log_of(&fixture, &head).contains("crate gates skipped"),
        "{}",
        log_of(&fixture, &head)
    );
    let pnpm: Vec<String> = fixture
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("pnpm "))
        .collect();
    assert_eq!(
        pnpm,
        [
            "pnpm install --frozen-lockfile in review",
            "pnpm typecheck in review",
            "pnpm test in review",
        ]
    );
}

#[test]
fn runs_the_crate_gates_when_a_path_beyond_the_unread_docs_changed() {
    for path in [
        "src/b.rs",
        "tools/hooks-rs/NOTES.md",
        ".claude/worker/NOTES.md",
        "plugins/core/README.md",
        "docs/a.txt",
        "README.md",
    ] {
        let (fixture, out, head) = second_verify(
            &format!("lead-docs-not-{}", path.replace('/', "-")),
            &[("docs/a.md", "text\n"), (path, "x\n")],
        );
        assert_eq!(out.code, 0, "{path}: {}", out.text());
        assert!(
            fixture.ran_the_crate_tests(),
            "{path}: {:?}",
            fixture.calls()
        );
        assert!(
            !log_of(&fixture, &head).contains("crate gates skipped"),
            "{path}"
        );
    }
}

#[test]
fn runs_the_crate_gates_when_the_lead_holds_no_trusted_green_tree() {
    // The earlier head was red, so nothing was stamped.
    let fixture = Fixture::new("lead-docs-red");
    let red = fixture.verify(&fixture.head, &[("STUB_FAIL", "test")]);
    assert_ne!(red.code, 0, "{}", red.text());
    assert_eq!(fixture.stamps(), "");
    let _ = fs::remove_file(fixture.root().join("calls"));
    let head = commit_files(&fixture, &[("docs/a.md", "text\n")]);
    let out = fixture.verify(&head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(fixture.ran_the_crate_tests(), "{:?}", fixture.calls());
    assert!(!log_of(&fixture, &head).contains("crate gates skipped"));

    // A line whose tree is not its commit's, then a stamps file that cannot be read.
    let stamped = fixture
        .stamps()
        .lines()
        .last()
        .and_then(|line| line.split(' ').nth(2).map(String::from))
        .expect("a stamped head");
    for (case, stamps) in [
        (
            "forged tree",
            format!("{} 2026-01-01T00:00:00Z {stamped}\n", "0".repeat(40)).into_bytes(),
        ),
        ("unreadable", vec![0xff, 0xfe, b'\n']),
    ] {
        fs::write(fixture.work.join("stamps"), stamps).expect("write the stamps");
        let _ = fs::remove_file(fixture.root().join("calls"));
        let head = commit_files(&fixture, &[("docs/b.md", case)]);
        let out = fixture.verify(&head, &[]);
        assert_eq!(out.code, 0, "{case}: {}", out.text());
        assert!(
            fixture.ran_the_crate_tests(),
            "{case}: {:?}",
            fixture.calls()
        );
        assert!(
            !log_of(&fixture, &head).contains("crate gates skipped"),
            "{case}"
        );
    }
}

#[test]
fn runs_the_crate_gates_for_a_docs_page_a_file_of_the_crate_names() {
    // A reader names a page by its path, or by its file name beside a directory constant, in a
    // test at any depth, in the sources or in the build script.
    let by_path = |page: &str| format!("const P: &str = \"{page}\";\n");
    let by_name = |page: &str| {
        let name = page.rsplit('/').next().unwrap_or(page);
        format!("const D: &str = \"docs/how-to/\";\nconst P: &str = \"{name}\";\n")
    };
    for (page, reader_path, reader_text) in [
        (
            "docs/how-to/adopt.md",
            "tools/hooks-rs/tests/r.rs",
            by_path("docs/how-to/adopt.md"),
        ),
        (
            "docs/how-to/move.md",
            "tools/hooks-rs/tests/r.rs",
            by_name("docs/how-to/move.md"),
        ),
        (
            "docs/how-to/deep.md",
            "tools/hooks-rs/tests/a/b/deep.rs",
            by_path("docs/how-to/deep.md"),
        ),
        (
            "docs/how-to/n.md",
            "tools/hooks-rs/src/n.rs",
            by_name("docs/how-to/n.md"),
        ),
        (
            "docs/how-to/bld.md",
            "tools/hooks-rs/build.rs",
            by_path("docs/how-to/bld.md"),
        ),
    ] {
        let fixture = Fixture::new(&format!("lead-docs-named-{}", page.replace('/', "-")));
        let first = commit_files(&fixture, &[(reader_path, &reader_text), (page, "a\n")]);
        let out = fixture.verify(&first, &[]);
        assert_eq!(out.code, 0, "{page}: {}", out.text());
        let _ = fs::remove_file(fixture.root().join("calls"));
        let head = commit_files(&fixture, &[(page, "b\n")]);
        let out = fixture.verify(&head, &[]);
        assert_eq!(out.code, 0, "{page}: {}", out.text());
        assert!(
            fixture.ran_the_crate_tests(),
            "{page} in {reader_path}: {:?}",
            fixture.calls()
        );
        assert!(
            !log_of(&fixture, &head).contains("crate gates skipped"),
            "{page} in {reader_path}"
        );
    }
}

/// Commit whatever the fixture's worktree holds now and return the new head.
fn commit_state(fixture: &Fixture) -> String {
    git(&fixture.tree, &["add", "-A"]);
    git(&fixture.tree, &["commit", "-qm", "state"]);
    git_stdout(&fixture.tree, &["rev-parse", "HEAD"])
}

#[test]
fn runs_the_crate_gates_when_the_crate_files_cannot_be_read_whole() {
    type Plant = fn(&Fixture);
    let cases: [(&str, Plant); 3] = [
        ("a link to a source", |fixture| {
            std::os::unix::fs::symlink("t.rs", fixture.tree.join("tools/hooks-rs/tests/l.rs"))
                .expect("plant the link");
        }),
        ("a source that is not text", |fixture| {
            fs::write(
                fixture.tree.join("tools/hooks-rs/tests/bin.rs"),
                [0xff, 0xfe, b'\n'],
            )
            .expect("write the file");
        }),
        ("no build script", |fixture| {
            fs::remove_file(fixture.tree.join("tools/hooks-rs/build.rs"))
                .expect("remove the build script");
        }),
    ];
    for (case, plant) in cases {
        let fixture = Fixture::new(&format!("lead-docs-unreadable-{}", case.replace(' ', "-")));
        plant(&fixture);
        let first = commit_state(&fixture);
        let out = fixture.verify(&first, &[]);
        assert_eq!(out.code, 0, "{case}: {}", out.text());
        let _ = fs::remove_file(fixture.root().join("calls"));
        let head = commit_files(&fixture, &[("docs/a.md", "text\n")]);
        let out = fixture.verify(&head, &[]);
        assert_eq!(out.code, 0, "{case}: {}", out.text());
        assert!(
            fixture.ran_the_crate_tests(),
            "{case}: {:?}",
            fixture.calls()
        );
        assert!(
            !log_of(&fixture, &head).contains("crate gates skipped"),
            "{case}"
        );
    }
}

#[test]
fn runs_the_crate_gates_when_the_green_tree_is_not_an_ancestor_of_the_head() {
    let fixture = Fixture::new("lead-docs-not-ancestor");
    let first = fixture.verify(&fixture.head, &[]);
    assert_eq!(first.code, 0, "{}", first.text());
    // The branch restarts from the base with the same files, a different commit with the green
    // tree, and one docs page more: only docs differ from the green tree, but it is no ancestor.
    git(&fixture.tree, &["reset", "-q", "--hard", &fixture.base]);
    write(&fixture.tree.join("tools/hooks-rs/src/a.rs"), "fn b() {}\n");
    write(&fixture.tree.join("a.ts"), "let a\n");
    git(&fixture.tree, &["add", "-A"]);
    git(&fixture.tree, &["commit", "-qm", "again"]);
    let head = commit_files(&fixture, &[("docs/a.md", "text\n")]);
    let _ = fs::remove_file(fixture.root().join("calls"));
    let out = fixture.verify(&head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(fixture.ran_the_crate_tests(), "{:?}", fixture.calls());
    assert!(!log_of(&fixture, &head).contains("crate gates skipped"));
}

fn set_mtime(path: &Path, seconds: u64) {
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(time))
        .expect("set the mtime");
}

fn mtime(path: &Path) -> std::time::SystemTime {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .expect("read the mtime")
}

#[test]
fn moves_the_kept_checkout_to_the_next_head_touching_only_the_files_that_changed() {
    let fixture = Fixture::new("lead-kept-checkout");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}LINT_CMD=\"\"\n"),
    );
    // A second head that changes a.ts alone.
    write(&fixture.tree.join("a.ts"), "let b\n");
    git(&fixture.tree, &["commit", "-qam", "c"]);
    let second = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);

    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let kept = fixture.checkout();
    let (source, changed) = (kept.join("tools/hooks-rs/src/a.rs"), kept.join("a.ts"));
    // What a build already made reads as old, a file the next run must not touch.
    set_mtime(&source, 1000);
    set_mtime(&changed, 1000);
    write(&kept.join("junk.txt"), "left by the branch's code\n");
    write(&kept.join("dep.ignored"), "left by the branch's code\n");

    // The same head again: nothing in the tree is written, and the build folder stays.
    let target = fixture.work.join("verify/target");
    write(&target.join("kept"), "a build\n");
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(mtime(&source), mtime_of(1000));
    assert_eq!(mtime(&changed), mtime_of(1000));
    assert!(!kept.join("junk.txt").exists() && !kept.join("dep.ignored").exists());
    assert!(target.join("kept").exists());
    assert_eq!(fixture.stamps().lines().count(), 2);

    // A head that changes one file: that file is new, the other is as the build left it.
    let out = fixture.verify(&second, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        mtime(&source),
        mtime_of(1000),
        "an unchanged file was rewritten"
    );
    assert!(
        mtime(&changed) > mtime_of(1000),
        "a changed file kept its old mtime"
    );
    assert_eq!(fs::read_to_string(&changed).expect("read"), "let b\n");
    assert_eq!(git_stdout(&kept, &["rev-parse", "HEAD"]), second);
    // Only the trees that went green are stamped.
    let stamps = fixture.stamps();
    assert_eq!(stamps.lines().count(), 3, "{stamps}");
    assert!(stamps.ends_with(&format!(" {second}\n")), "{stamps}");
}

fn mtime_of(seconds: u64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)
}

#[test]
fn restores_a_tracked_file_the_last_run_changed() {
    let fixture = Fixture::new("lead-tampered-file");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}LINT_CMD=\"\"\n"),
    );
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let kept = fixture.checkout();
    write(&kept.join("a.ts"), "tampered\n");
    write(&kept.join("tools/hooks-rs/src/a.rs"), "tampered\n");
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fs::read_to_string(kept.join("a.ts")).unwrap(), "let a\n");
    assert_eq!(
        fs::read_to_string(kept.join("tools/hooks-rs/src/a.rs")).unwrap(),
        "fn b() {}\n"
    );
}

/// A fixture with no lint, verified once, whose kept checkout has `a.rs` marked old.
fn kept_after_a_run(test: &str) -> (Fixture, PathBuf) {
    let fixture = Fixture::new(test);
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}LINT_CMD=\"\"\n"),
    );
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let kept = fixture.checkout();
    set_mtime(&kept.join("tools/hooks-rs/src/a.rs"), 1000);
    (fixture, kept)
}

fn entry_of(kept: &Path) -> PathBuf {
    let text = fs::read_to_string(kept.join(".git")).expect("the git file");
    PathBuf::from(
        text.trim_end()
            .strip_prefix("gitdir: ")
            .expect("a git file"),
    )
}

#[test]
fn restores_a_file_the_last_run_marked_skip_worktree_or_assume_unchanged() {
    for flag in ["--skip-worktree", "--assume-unchanged"] {
        let (fixture, kept) = kept_after_a_run("lead-flagged-file");
        git(&kept, &["update-index", flag, "a.ts"]);
        write(&kept.join("a.ts"), "tampered\n");
        let out = fixture.verify(&fixture.head, &[]);
        assert_eq!(out.code, 0, "{flag}: {}", out.text());
        assert_eq!(fs::read_to_string(kept.join("a.ts")).unwrap(), "let a\n");
    }
}

#[test]
fn makes_a_checkout_again_when_the_entry_holds_sparse_or_worktree_settings() {
    for name in ["config.worktree", "info/sparse-checkout"] {
        let (fixture, kept) = kept_after_a_run("lead-entry-state");
        write(&entry_of(&kept).join(name), "\n");
        let out = fixture.verify(&fixture.head, &[]);
        assert_eq!(out.code, 0, "{name}: {}", out.text());
        let source = kept.join("tools/hooks-rs/src/a.rs");
        assert!(mtime(&source) > mtime_of(1000), "{name}: the tree was kept");
    }
}

#[test]
fn makes_a_checkout_again_for_a_head_that_brings_a_submodule() {
    let (fixture, kept) = kept_after_a_run("lead-new-submodule");
    // The second head makes `sub`, where the last run left a file, a submodule.
    let cache = format!("160000,{},sub", fixture.head);
    git(
        &fixture.tree,
        &["update-index", "--add", "--cacheinfo", &cache],
    );
    git(&fixture.tree, &["commit", "-qm", "sub"]);
    let second = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);
    write(&kept.join("sub/leftover.txt"), "from the last run\n");
    let out = fixture.verify(&second, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let source = kept.join("tools/hooks-rs/src/a.rs");
    assert!(mtime(&source) > mtime_of(1000), "the tree was kept");
    assert!(!kept.join("sub/leftover.txt").exists());
}

#[test]
fn makes_a_checkout_again_for_a_head_that_changes_an_attributes_file() {
    let (fixture, kept) = kept_after_a_run("lead-new-attributes");
    write(&fixture.tree.join(".gitattributes"), "* text eol=crlf\n");
    git(&fixture.tree, &["add", ".gitattributes"]);
    git(&fixture.tree, &["commit", "-qm", "attributes"]);
    let second = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);
    let out = fixture.verify(&second, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let source = kept.join("tools/hooks-rs/src/a.rs");
    assert!(mtime(&source) > mtime_of(1000), "the tree was kept");
}

#[test]
fn makes_a_checkout_again_for_a_head_that_drops_an_attributes_file() {
    let fixture = Fixture::new("lead-dropped-attributes");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}LINT_CMD=\"\"\n"),
    );
    write(&fixture.tree.join(".gitattributes"), "*.md text\n");
    git(&fixture.tree, &["add", ".gitattributes"]);
    git(&fixture.tree, &["commit", "-qm", "attributes"]);
    let first = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);
    let out = fixture.verify(&first, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let source = fixture.checkout().join("tools/hooks-rs/src/a.rs");
    set_mtime(&source, 1000);
    git(&fixture.tree, &["rm", "-q", ".gitattributes"]);
    git(&fixture.tree, &["commit", "-qm", "drop"]);
    let second = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);
    let out = fixture.verify(&second, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(mtime(&source) > mtime_of(1000), "the tree was kept");
}

#[test]
fn makes_a_checkout_again_when_the_kept_head_has_an_attributes_file() {
    let fixture = Fixture::new("lead-kept-attributes");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}LINT_CMD=\"\"\n"),
    );
    write(&fixture.tree.join(".gitattributes"), "*.md text\n");
    git(&fixture.tree, &["add", ".gitattributes"]);
    git(&fixture.tree, &["commit", "-qm", "attributes"]);
    let head = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);
    let out = fixture.verify(&head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let kept = fixture.checkout();
    let source = kept.join("tools/hooks-rs/src/a.rs");
    set_mtime(&source, 1000);
    let out = fixture.verify(&head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(mtime(&source) > mtime_of(1000), "the tree was kept");
}

#[test]
fn makes_a_checkout_again_when_a_filter_is_configured() {
    let (fixture, kept) = kept_after_a_run("lead-filter");
    let global = fixture.root().join("gitconfig");
    write(&global, "[filter \"x\"]\n\tsmudge = cat\n");
    let global = global.display().to_string();
    let out = fixture.verify(&fixture.head, &[("GIT_CONFIG_GLOBAL", &global)]);
    assert_eq!(out.code, 0, "{}", out.text());
    let source = kept.join("tools/hooks-rs/src/a.rs");
    assert!(mtime(&source) > mtime_of(1000), "the tree was kept");
}

#[test]
fn ignores_a_line_ending_setting_of_the_lead_s_own_git_config() {
    let (fixture, kept) = kept_after_a_run("lead-autocrlf");
    let global = fixture.root().join("gitconfig");
    write(&global, "[core]\n\tautocrlf = true\n\teol = crlf\n");
    let global = global.display().to_string();
    write(&kept.join("a.ts"), "let a\r\n");
    let out = fixture.verify(&fixture.head, &[("GIT_CONFIG_GLOBAL", &global)]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fs::read_to_string(kept.join("a.ts")).unwrap(), "let a\n");
}

#[test]
fn restores_a_file_the_last_run_changed_only_in_its_line_endings() {
    let (fixture, kept) = kept_after_a_run("lead-line-endings");
    // The run rewrote the file with CRLF only and staged it under the lead's `core.autocrlf`:
    // the index took its new stat, and the file hashes as its blob.
    let global = fixture.root().join("gitconfig");
    write(&global, "[core]\n\tautocrlf = input\n");
    write(&kept.join("a.ts"), "let a\r\n");
    // An old mtime keeps the entry from being racily clean, which git would hash again.
    set_mtime(&kept.join("a.ts"), 1000);
    let add = run(
        git_command(&kept)
            .env("GIT_CONFIG_GLOBAL", &global)
            .args(["add", "a.ts"]),
        "",
    );
    assert_eq!(add.code, 0, "{}", add.text());
    let status = run(
        git_command(&kept)
            .env("GIT_CONFIG_GLOBAL", &global)
            .args(["status", "--porcelain"]),
        "",
    );
    assert_eq!(status.stdout, "", "{}", status.text());
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fs::read_to_string(kept.join("a.ts")).unwrap(), "let a\n");
}

#[test]
fn makes_a_checkout_again_when_its_git_file_is_not_an_entry_of_the_store() {
    let fixture = Fixture::new("lead-foreign-git");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}LINT_CMD=\"\"\n"),
    );
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let kept = fixture.checkout();
    let store = fixture.work.join("store.git").display().to_string();

    // An entry elsewhere that does not name the checkout back, and a checkout that is a link to
    // a directory holding a file the clean must not delete.
    let foreign = fixture.root().join("foreign/worktrees/x");
    write(&foreign.join("commondir"), "../..\n");
    write(&foreign.join("marker"), "mine\n");
    let outside = fixture.root().join("outside");
    write(&outside.join("sentinel"), "mine\n");
    for plant in ["foreign", "link"] {
        if plant == "foreign" {
            write(
                &kept.join(".git"),
                &format!("gitdir: {}\n", foreign.display()),
            );
        } else {
            fs::remove_dir_all(&kept).expect("delete the checkout");
            std::os::unix::fs::symlink(&outside, &kept).expect("link the checkout");
        }
        let out = fixture.verify(&fixture.head, &[]);
        assert_eq!(out.code, 0, "{plant}: {}", out.text());
        assert!(foreign.join("marker").exists(), "{plant}");
        assert!(outside.join("sentinel").exists(), "{plant}");
        let text = fs::read_to_string(kept.join(".git")).expect("the git file");
        assert!(
            text.contains(&format!("{store}/worktrees/")),
            "{plant}: {text}"
        );
    }
}

#[test]
fn keeps_the_checkout_under_a_relative_state_directory_with_a_parent_step() {
    let fixture = Fixture::new("lead-dotdot-work");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}LINT_CMD=\"\"\n"),
    );
    let verify = || {
        let mut command = fixture.command(&fixture.main, "verify", &fixture.head);
        run(command.env("AGENT_WORK", "../work"), "")
    };
    let out = verify();
    assert_eq!(out.code, 0, "{}", out.text());
    let source = fixture.checkout().join("tools/hooks-rs/src/a.rs");
    set_mtime(&source, 1000);
    let out = verify();
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        mtime(&source),
        mtime_of(1000),
        "the checkout was made again"
    );
}

#[test]
fn verifies_two_heads_side_by_side_each_in_a_directory_of_its_own() {
    let fixture = Fixture::new("lead-two-slots");
    write(
        &fixture.main.join(".claude/project.env"),
        // No lint: it adds nothing here, and a sandbox can refuse the shell it starts.
        &format!("{ENV}LINT_CMD=\"\"\nGATE_SLOTS=2\n"),
    );
    write(&fixture.tree.join("a.ts"), "let b\n");
    git(&fixture.tree, &["commit", "-qam", "c"]);
    let second = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);
    let meet = fixture.root().join("meet");
    fs::create_dir(&meet).expect("create the meeting place");
    let meet = meet.display().to_string();

    std::thread::scope(|scope| {
        let runs = [&fixture.head, &second].map(|head| {
            let (fixture, meet) = (&fixture, &meet);
            scope.spawn(move || fixture.verify(head, &[("STUB_MEET", meet)]))
        });
        for run in runs {
            let out = run.join().expect("join the verify");
            assert_eq!(out.code, 0, "{}", out.text());
        }
    });

    let calls = fixture.calls();
    for dir in ["verify", "verify/slot-2"] {
        let dir = fixture.work.join(dir);
        let (checkout, target) = (dir.join("tree"), dir.join("target"));
        let tests = format!(
            "cargo test locked in {}/tools/hooks-rs to {}",
            checkout.display(),
            target.display()
        );
        assert!(calls.contains(&tests), "{calls:?}");
        assert!(checkout.join("a.ts").exists(), "the checkout was not kept");
    }
    assert_eq!(fixture.stamps().lines().count(), 2);
}

#[test]
fn takes_over_the_checkout_entry_a_killed_run_left_in_the_store() {
    let fixture = Fixture::new("lead-stale-entry");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}LINT_CMD=\"\"\n"),
    );
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let store = fixture.work.join("store.git").display().to_string();
    let checkout = fixture.checkout().display().to_string();
    let git_store = |args: &[&str]| {
        let args = [&["--git-dir", &store, "worktree"], args].concat();
        git_stdout(&fixture.main, &args)
    };
    // Locked, as a run killed during `worktree add` leaves it. The checkout deleted, then its
    // parent too.
    for gone in [fixture.checkout(), fixture.work.join("verify")] {
        git_store(&["remove", "--force", "--force", &checkout]);
        git_store(&["add", "-q", "--detach", "--lock", &checkout, &fixture.head]);
        fs::remove_dir_all(&gone).expect("delete the checkout");
        let out = fixture.verify(&fixture.head, &[]);
        assert_eq!(out.code, 0, "without {}: {}", gone.display(), out.text());
    }
}

#[test]
fn leaves_the_checkout_entry_of_another_run_in_the_store() {
    let fixture = Fixture::new("lead-other-entry");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}LINT_CMD=\"\"\n"),
    );
    // The store holds the head, for the entry planted before the run.
    let stored = run(&mut fixture.command(&fixture.main, "store", BRANCH), "");
    assert_eq!(stored.code, 0, "{}", stored.text());
    let store = fixture.work.join("store.git").display().to_string();
    let other = fixture
        .work
        .join("verify/slot-2/tree")
        .display()
        .to_string();
    let git_store = |args: &[&str]| {
        let args = [&["--git-dir", &store, "worktree"], args].concat();
        git_stdout(&fixture.main, &args)
    };
    // An entry with no directory, as another run's is while git makes it.
    git_store(&["add", "-q", "--detach", &other, &fixture.head]);
    fs::remove_dir_all(&other).expect("delete the other checkout");
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let listed = git_store(&["list"]);
    assert!(listed.contains(&other), "{listed}");
}

#[test]
fn refuses_to_verify_under_a_gate_slots_that_counts_no_slot() {
    let fixture = Fixture::new("lead-bad-slots");
    write(
        &fixture.main.join(".claude/project.env"),
        &format!("{ENV}GATE_SLOTS=\"0\"\n"),
    );
    let out = fixture.verify(&fixture.head, &[]);
    fixture.assert_refused(&out, "verify: GATE_SLOTS must be");
}

#[test]
fn refuses_a_profile_that_is_not_utf_8_before_any_gate() {
    let fixture = Fixture::new("lead-latin-1");
    let profile = fixture.main.join(".claude/project.env");
    fs::write(&profile, b"# caf\xe9\n").expect("write");
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 1, "{}", out.text());
    let named = profile.display().to_string();
    assert!(out.stderr.contains(&named), "{}", out.text());
    assert_eq!(fixture.calls(), Vec::<String>::new());
    assert_eq!(fixture.stamps(), "");
}

#[test]
fn a_relative_state_directory_holds_the_stamp_and_the_build() {
    let fixture = Fixture::new("lead-relative-work");
    let mut command = fixture.command(&fixture.main, "verify", &fixture.head);
    let out = run(command.env("AGENT_WORK", "../work"), "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.stamps().lines().count(), 1);
    let target = fixture.main.join("../work/verify/target");
    let target = format!(" to {}", target.display());
    let calls = fixture.calls();
    assert!(
        calls.iter().any(|call| call.ends_with(&target)),
        "{calls:?}"
    );
}

#[test]
fn takes_the_base_from_origin_though_the_tracking_ref_names_the_head() {
    let fixture = Fixture::new("lead-planted-ref");
    let tracking = "refs/remotes/origin/main";
    git(&fixture.main, &["update-ref", tracking, &fixture.head]);
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(fixture.ran_the_crate_tests(), "{:?}", fixture.calls());
}

// A git that, when a fetch fails, waits up to 60 s for the fetch of a second run to fail too.
// One of the two then removes $LOCK, once: a retry may hold a lock of that name next.
// $PPID is the run, one per run.
const LOCKED_FETCH_GIT: &str = "#!/bin/bash
\"$REAL_GIT\" \"$@\"
status=$?
if [ $status != 0 ] && [[ \" $* \" == *\" fetch \"* ]]; then
  touch \"$MEET/$PPID\"
  for _ in $(seq 600); do
    [ -e \"$MEET.removed\" ] && break
    if [ \"$(ls \"$MEET\" | wc -l)\" -ge 2 ] && mkdir \"$MEET.claim\" 2>/dev/null; then
      rm -f \"$LOCK\"
      touch \"$MEET.removed\"
      break
    fi
    sleep 0.1
  done
fi
exit $status
";

#[test]
fn two_first_fetches_that_meet_a_locked_ref_both_pass() {
    let fixture = Fixture::new("lead-locked-ref");
    executable(&fixture.root().join("bin/git"), LOCKED_FETCH_GIT);
    let store = fixture.work.join("store.git");
    git(
        &fixture.main,
        &["init", "-q", "--bare", &store.display().to_string()],
    );
    // As a third run's fetch of the trunk's tip holds it.
    let lock = store.join(format!("refs/lead/{}.lock", fixture.base));
    write(&lock, "");
    let meet = fixture.root().join("meet");
    fs::create_dir(&meet).expect("create the meeting place");

    std::thread::scope(|scope| {
        let runs = [(); 2].map(|()| {
            scope.spawn(|| {
                let mut command = fixture.command(&fixture.main, "store", BRANCH);
                command
                    .env("REAL_GIT", find_git())
                    .env("MEET", &meet)
                    .env("LOCK", &lock);
                run(&mut command, "")
            })
        });
        for run in runs {
            let out = run.join().expect("join the store");
            assert_eq!(out.code, 0, "{}", out.text());
        }
    });
    assert!(!lock.exists(), "no fetch met the lock");
}

#[test]
fn a_forged_tree_object_does_not_skip_the_crate_gates() {
    let fixture = Fixture::new("lead-forged-tree");
    let crate_tree = |commit: &str| {
        git_stdout(
            &fixture.main,
            &["rev-parse", &format!("{commit}:tools/hooks-rs")],
        )
    };
    let (before, after) = (crate_tree(&fixture.base), crate_tree(&fixture.head));
    // The lead's store holds the head before the plant, so no copy meets the forged object.
    let store = fixture.work.join("store.git").display().to_string();
    git(&fixture.main, &["init", "-q", "--bare", &store]);
    let held = format!("{0}:refs/lead/{0}", fixture.head);
    git(&fixture.main, &["push", "-q", &store, &held]);
    forge_object(&fixture.main, &before, &after);
    // Prove the plant fires: in the shared store the branch now leaves the crate alone.
    let diff = [
        "diff",
        "--quiet",
        &fixture.base,
        &fixture.head,
        "--",
        "tools/hooks-rs",
    ];
    let shared = run(git_command(&fixture.main).args(diff), "");
    assert_eq!(shared.code, 0, "{}", shared.text());

    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(fixture.ran_the_crate_tests(), "{:?}", fixture.calls());
}

#[test]
fn stamps_nothing_for_a_red_crate_gate() {
    let fixture = Fixture::new("lead-red-gate");
    let out = fixture.verify(&fixture.head, &[("STUB_FAIL", "cargo clippy")]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(out.stderr.contains("verify: red:"), "{}", out.stderr);
    assert_eq!(fixture.stamps(), "");
}

#[test]
fn runs_no_gate_after_a_red_install() {
    let fixture = Fixture::new("lead-red-install");
    let out = fixture.verify(&fixture.head, &[("STUB_FAIL", "install")]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.calls().len(), 1, "{:?}", fixture.calls());
    assert_eq!(fixture.stamps(), "");
}

#[test]
fn takes_the_commands_from_the_main_checkout() {
    let fixture = Fixture::new("lead-config");
    write(
        &fixture.tree.join(".claude/project.env"),
        "TEST_CMD=\"stub planted\"\n",
    );
    git(&fixture.tree, &["commit", "-qam", "config"]);
    let head = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);
    let out = fixture.verify(&head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let calls = fixture.calls();
    assert!(
        calls.iter().any(|call| call.starts_with("test ")),
        "{calls:?}"
    );
    assert!(
        !calls.iter().any(|call| call.starts_with("planted ")),
        "{calls:?}"
    );
}

#[test]
fn refuses_to_verify_without_the_commands_the_main_checkout_commits() {
    let fixture = Fixture::new("lead-no-commands");
    fs::remove_file(fixture.main.join(".claude/project.env")).expect("remove");
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("commands would run"), "{}", out.text());
    assert_eq!(fixture.calls(), Vec::<String>::new());
    assert_eq!(fixture.stamps(), "");
}

#[test]
fn reads_what_the_main_checkout_commits_past_a_replace_ref() {
    let fixture = Fixture::new("lead-replaced");
    let main = &fixture.main;
    let head = git_stdout(main, &["rev-parse", "HEAD"]);
    git(main, &["rm", "-q", ".claude/project.env"]);
    let tree = git_stdout(main, &["write-tree"]);
    let without = git_stdout(main, &["commit-tree", &tree, "-m", "without"]);
    git(main, &["replace", &head, &without]);
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("commands would run"), "{}", out.text());
    assert_eq!(fixture.calls(), Vec::<String>::new());
}

#[test]
fn refuses_all_but_a_full_commit_id() {
    let fixture = Fixture::new("lead-not-an-id");
    // The store holds SHA-1 ids alone.
    let longer = "a".repeat(64);
    for arg in [BRANCH, &fixture.head[..12], &longer] {
        let out = fixture.verify(arg, &[]);
        fixture.assert_refused(&out, "full commit id");
    }
}

#[test]
fn an_empty_file_left_at_the_verify_directory_does_not_stop_verify() {
    let fixture = Fixture::new("lead-empty-verify");
    write(&fixture.work.join("verify"), "");
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn refuses_a_commit_it_cannot_copy() {
    let fixture = Fixture::new("lead-unknown");
    let out = fixture.verify(&"1".repeat(40), &[]);
    fixture.assert_refused(&out, "into the lead's store");
}

#[test]
fn refuses_a_head_when_origin_has_no_trunk() {
    let fixture = Fixture::new("lead-no-trunk");
    let origin = fixture.root().join("origin.git");
    git(&origin, &["update-ref", "-d", "refs/heads/main"]);
    let out = fixture.verify(&fixture.head, &[]);
    fixture.assert_refused(&out, "origin has no branch main");
}

#[test]
fn refuses_to_verify_a_head_for_a_worker_session() {
    let fixture = Fixture::new("lead-worker");
    let mut command = fixture.command(&fixture.main, "verify", &fixture.head);
    let out = run(command.env("AGENT_WORKER", "w-1"), "");
    fixture.assert_refused(&out, "not in a worker session");
}

#[test]
fn refuses_to_verify_a_head_from_a_worktree() {
    let fixture = Fixture::new("lead-from-tree");
    let out = run(
        &mut fixture.command(&fixture.tree, "verify", &fixture.head),
        "",
    );
    fixture.assert_refused(&out, "main checkout");
}

#[test]
fn store_prints_the_ids_the_lead_reads_a_branch_by() {
    let fixture = Fixture::new("lead-store");
    let tracking = "refs/remotes/origin/main";
    git(&fixture.main, &["update-ref", tracking, &fixture.head]);
    let out = run(&mut fixture.command(&fixture.main, "store", BRANCH), "");
    assert_eq!(out.code, 0, "{}", out.text());
    let store = fixture.work.join("store.git").display().to_string();
    assert_eq!(
        out.stdout,
        format!(
            "store: {store}\nbase: {}\nhead: {}\n",
            fixture.base, fixture.head
        )
    );
    let range = format!("{}...{}", fixture.base, fixture.head);
    let changed = git_stdout(
        &fixture.main,
        &["--git-dir", &store, "diff", "--name-only", &range],
    );
    assert_eq!(changed, "a.ts\ntools/hooks-rs/src/a.rs");
}

#[test]
fn store_refuses_a_branch_that_is_not_there() {
    let fixture = Fixture::new("lead-store-missing");
    let out = run(
        &mut fixture.command(&fixture.main, "store", "feature/issue-9"),
        "",
    );
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("no branch"), "{}", out.stderr);
    assert_eq!(out.stdout, "");
}

const SAY: &str = "test x::y ... FAILED\\nerror: test failed, to rerun pass `--test lead_verify`";

#[test]
fn names_the_failing_test_on_the_red_line() {
    let fixture = Fixture::new("lead-red-names");
    let out = fixture.verify(
        &fixture.head,
        &[("STUB_FAIL", "cargo test"), ("STUB_SAY", SAY)],
    );
    assert_ne!(out.code, 0, "{}", out.text());
    let line = out.stderr.lines().next().expect("the verdict");
    assert_eq!(
        line,
        "verify: red: cd tools/hooks-rs && cargo test --release --locked -- failing: lead_verify: x::y"
    );
    assert_eq!(fixture.stamps(), "");
}

fn fast_lane(fixture: &Fixture, binary: &str, stub: &[(&str, &str)]) -> Output {
    let mut command = fixture.command(&fixture.main, "verify", &fixture.head);
    run(
        command.args(["--test", binary]).envs(stub.iter().copied()),
        "",
    )
}

#[test]
fn runs_one_test_binary_and_stamps_nothing_on_the_fast_lane() {
    let fixture = Fixture::new("lead-fast-lane");
    let out = fast_lane(&fixture, "lead_verify", &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let id = &fixture.head[..7];
    assert!(
        out.stdout.starts_with(&format!(
            "fast lane: --test lead_verify passed on {id}; not a verify, nothing stamped\nlog: "
        )),
        "{}",
        out.stdout
    );
    let calls = fixture.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("install "), "{calls:?}");
    let args = fs::read_to_string(fixture.root().join("calls.args")).expect("cargo's arguments");
    assert_eq!(args, "test --release --locked --test lead_verify\n");
    assert_eq!(fixture.stamps(), "");
    fixture.assert_no_worktree_stamp();

    let stub = [("STUB_FAIL", "cargo test"), ("STUB_SAY", SAY)];
    let out = fast_lane(&fixture, "lead_verify", &stub);
    assert_ne!(out.code, 0, "{}", out.text());
    let line = out.stderr.lines().next().expect("the verdict");
    assert!(line.ends_with("-- failing: lead_verify: x::y"), "{line}");
    assert_eq!(fixture.stamps(), "");
}

#[test]
fn refuses_a_test_binary_name_that_is_not_one() {
    let fixture = Fixture::new("lead-fast-lane-name");
    for name in ["a b; rm", "--help", "-p", "--run"] {
        let out = fast_lane(&fixture, name, &[]);
        fixture.assert_refused(&out, "--test takes the name of one cargo test binary");
    }
    // The ticket's order is the same run.
    let mut command = fixture.command(&fixture.main, "verify", "--test");
    let out = run(command.args(["lead_verify", &fixture.head]), "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        out.stdout.starts_with("fast lane: --test lead_verify"),
        "{}",
        out.stdout
    );
}

/// The run of a commit runs itself again twice, and the gates still get the caller's `PATH`.
#[test]
fn the_lead_s_run_of_a_commit_keeps_the_callers_path() {
    let fixture = Fixture::new("caller-path");
    let env = "TEST_CMD=\"own-tool && ! printenv VERIFY_GATE_PATH\"\n";
    write(&fixture.main.join(".claude/project.env"), env);
    executable(&fixture.tree.join("bin/own-tool"), "#!/bin/sh\ntrue\n");
    git(&fixture.tree, &["add", "bin"]);
    git(&fixture.tree, &["commit", "-qm", "tool"]);
    let head = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);

    let path = format!(
        "bin:{}:{}",
        fixture.root().join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = fixture.verify(&head, &[("PATH", &path)]);
    assert_eq!(out.code, 0, "{}", out.text());
}

/// The lead's run of a commit: contained, and by the lead's profile, not the branch's.
#[test]
fn the_lead_s_run_of_a_commit_is_contained() {
    if common::nested() {
        return;
    }
    let fixture = Fixture::new("contained");
    let home = fixture.root().join("home");
    write(&home.join("notes"), "n\n");
    executable(&fixture.root().join("bin/cargo"), "#!/bin/sh\nexit 0\n");
    let notes = home.join("notes").display().to_string();
    // What the lead's profile reopens reads, which takes the lead's main checkout.
    write(&home.join("allowed"), "a\n");
    let allowed = home.join("allowed").display().to_string();
    let test = format!(
        "INSTALL_CMD=\"! cat '{notes}'\"\nTEST_CMD=\"cat '{allowed}' && ! cat '{notes}'\"\n"
    );
    // No file switches the sandbox off, the lead's own included.
    let lead = format!("VERIFY_SANDBOX=\"off\"\nVERIFY_ALLOWED_READS=\"~/allowed\"\n{test}");
    write(&fixture.main.join(".claude/project.env"), &lead);
    let planted = "VERIFY_SANDBOX=\"off\"\nVERIFY_ALLOWED_READS=\"~/\"\n";
    write(&fixture.tree.join(".claude/project.env"), planted);
    git(&fixture.tree, &["commit", "-qam", "widen"]);
    let head = git_stdout(&fixture.tree, &["rev-parse", "HEAD"]);

    let mut command = fixture.command(&fixture.main, "verify", &head);
    let out = run(command.env("HOME", &home).env_remove("VERIFY_SANDBOX"), "");
    assert_eq!(out.code, 0, "{}", out.text());
    let by = if cfg!(target_os = "macos") {
        "Sandbox: seatbelt."
    } else {
        "Sandbox: bwrap."
    };
    assert!(out.text().contains(by), "{}", out.text());
}
