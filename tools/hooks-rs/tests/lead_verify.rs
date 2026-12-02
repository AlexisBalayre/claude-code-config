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
            .env("AGENT_WORK", &self.work);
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
    assert_eq!(out.stdout, "AUDIT hit term LET a.ts:1\n");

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
fn audits_the_name_of_an_added_empty_file() {
    let fixture = Fixture::new("lead-audit-empty");
    write(&fixture.tree.join("acme/.keep"), "");
    git(&fixture.tree, &["add", "acme/.keep"]);
    git(&fixture.tree, &["commit", "-qm", "keep"]);
    let terms = fixture.root().join("terms");
    write(&terms, "Acme\n");
    let mut command = fixture.command(&fixture.main, "audit", BRANCH);
    let out = run(command.arg("--terms").arg(&terms), "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(out.stdout, "AUDIT hit term Acme filename:2\n");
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
    assert!(!fixture.checkout().exists(), "the checkout was left behind");

    // The checkout's path serves again.
    let out = fixture.verify(&fixture.head, &[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(fixture.stamps().lines().count(), 2);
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
        assert!(!checkout.exists(), "the checkout was left behind");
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
    let listed = git_store(&["list"]);
    assert!(
        !listed.contains(&checkout),
        "an entry was left behind: {listed}"
    );
    // Locked, as a run killed during `worktree add` leaves it. The checkout deleted, then its
    // parent too.
    for gone in [fixture.checkout(), fixture.work.join("verify")] {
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
    assert!(!fixture.checkout().exists(), "the checkout was left behind");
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
    assert!(!fixture.checkout().exists(), "the checkout was left behind");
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
