mod common;

use common::{executable, hook, path_with, run, write, Output, TempDir};
use std::path::PathBuf;

const GOOD: &str =
    r#"{"type":"result","subtype":"success","is_error":false,"result":"two breaks"}"#;

/// A job whose snapshot, claude and check are stubs that record their calls and take their
/// reply and exit codes from files beside them.
struct Job(TempDir);

impl Job {
    fn new() -> Job {
        let job = Job(TempDir::new("scheduled"));
        executable(
            &job.path("bin/claude"),
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$JOB/args\"\npwd > \"$JOB/cwd\"\n\
             ls -A > \"$JOB/around\"\n\
             echo \"${CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD-unset}\" > \"$JOB/env\"\n\
             cat > \"$JOB/stdin\"\nwhile [ $# -gt 0 ]; do\n\
             if [ \"$1\" = --add-dir ]; then cat \"$2/input.txt\" > \"$JOB/read\"; fi\n\
             shift\ndone\ncat \"$JOB/reply\"\nexit \"$(cat \"$JOB/claude-exit\")\"\n",
        );
        executable(
            &job.path("snapshot"),
            "#!/bin/sh\necho \"$1 $2\" >> \"$JOB/windows\"\necho data > \"$3/input.txt\"\n\
             ls -ld \"$3\" > \"$JOB/mode\"\nif [ -f \"$JOB/nested\" ]; then . \"$JOB/nested\"; fi\n\
             exit \"$(cat \"$JOB/snapshot-exit\")\"\n",
        );
        executable(
            &job.path("check"),
            "#!/bin/sh\necho \"$2 $3 $(cat \"$1\")\" > \"$JOB/checked\"\necho looked\n\
             exit \"$(cat \"$JOB/check-exit\")\"\n",
        );
        write(&job.path("prompt.md"), "Count the breaks.");
        job.reply(GOOD);
        for code in ["claude-exit", "snapshot-exit", "check-exit"] {
            write(&job.path(code), "0");
        }
        job
    }

    fn path(&self, file: &str) -> PathBuf {
        self.0.path().join(file)
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.path(file)).unwrap_or_default()
    }

    fn reply(&self, json: &str) {
        write(&self.path("reply"), json);
    }

    fn run(&self) -> Output {
        let mut command = hook("scheduled-run");
        command
            .env("PATH", path_with(&[&self.path("bin")]))
            .env("JOB", self.0.path())
            .env("TMPDIR", self.0.path())
            .env("CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD", "1");
        for (flag, value) in [
            ("--state", self.path("state")),
            ("--prompt", self.path("prompt.md")),
            ("--snapshot", self.path("snapshot")),
            ("--check", self.path("check")),
        ] {
            command.arg(flag).arg(value);
        }
        run(command.args(["--max-budget-usd", "0.50"]), "")
    }

    /// The files of the state directory, the lock aside.
    fn state(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.path("state"))
            .expect("read the state directory")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .into_string()
                    .expect("utf-8")
            })
            .filter(|name| name != "lock")
            .collect();
        names.sort();
        names
    }

    /// The `<since> <until>` of each snapshot so far.
    fn windows(&self) -> Vec<(u64, u64)> {
        self.read("windows")
            .lines()
            .map(|line| {
                let (since, until) = line.split_once(' ').expect("two times");
                (since.parse().expect("since"), until.parse().expect("until"))
            })
            .collect()
    }
}

#[test]
fn a_good_run_publishes_its_output_and_moves_the_window() {
    let job = Job::new();
    let out = job.run();
    assert_eq!(out.code, 0, "{}", out.stderr);

    let (since, until) = job.windows()[0];
    assert_eq!(since, 0);
    let output = format!("0-{until}.md");
    assert_eq!(out.stdout.lines().count(), 1, "{}", out.stdout);
    assert!(out.stdout.trim_end().ends_with(&output), "{}", out.stdout);
    assert_eq!(job.state(), [output.clone(), "window".to_owned()]);
    assert_eq!(job.read(&format!("state/{output}")), "two breaks");
    assert_eq!(job.read("state/window"), format!("{until}\n"));
    assert_eq!(job.read("checked"), format!("0 {until} two breaks\n"));

    assert_eq!(job.run().code, 0);
    assert_eq!(job.windows()[1].0, until);
}

#[test]
fn claude_runs_on_the_snapshot_with_no_tool_that_writes() {
    let job = Job::new();
    write(&job.path("state/inputs/stale"), "left by a killed run");
    write(&job.path("state/cwd/CLAUDE.md"), "left by a killed run");
    assert_eq!(job.run().code, 0);
    // Under the state directory, not the temp directory that others can write.
    let state = job.path("state").canonicalize().expect("the state");
    let (inputs, cwd) = (state.join("inputs"), state.join("cwd"));
    let added = inputs.to_str().expect("utf-8");
    let args = job.read("args");
    let args: Vec<&str> = args.lines().collect();
    assert_eq!(
        args,
        [
            "-p",
            "--strict-mcp-config",
            "--tools",
            "Read,Glob,Grep",
            "--no-session-persistence",
            "--restricted",
            "--permission-mode",
            "dontAsk",
            "--output-format",
            "json",
            "--add-dir",
            added,
            "--max-budget-usd",
            "0.50",
        ]
    );
    let (since, until) = job.windows()[0];
    assert!(job.read("stdin").starts_with("Count the breaks."));
    assert!(job
        .read("stdin")
        .contains(&format!("from {since} to {until}")));
    assert!(job.read("stdin").contains(&format!("files in {added}.")));
    assert_eq!(job.read("read"), "data\n");
    // claude starts where no file of the snapshot can be taken for its project.
    assert_eq!(job.read("cwd"), format!("{}\n", cwd.display()));
    assert_eq!(job.read("around"), "");
    assert_eq!(job.read("env"), "unset\n");
    assert!(!inputs.exists() && !cwd.exists(), "a directory is left");
    assert!(
        job.read("mode").starts_with("drwx------"),
        "{}",
        job.read("mode")
    );
}

#[test]
fn a_snapshot_that_holds_a_link_or_claude_configuration_is_refused() {
    for (nested, found) in [
        ("ln -s \"$JOB/prompt.md\" \"$3/link\"", "symbolic link"),
        (
            "mkdir \"$3/dir\" && ln -s / \"$3/dir/link\"",
            "symbolic link",
        ),
        (
            "rm \"$3/input.txt\" && rmdir \"$3\" && ln -s \"$JOB\" \"$3\"",
            "symbolic link",
        ),
        ("mkdir \"$3/.claude\"", "Claude configuration"),
        ("mkdir -p \"$3/repo/.Claude\"", "Claude configuration"),
    ] {
        let job = Job::new();
        write(&job.path("state/window"), "1000\n");
        write(&job.path("nested"), nested);
        let out = job.run();
        assert_eq!(out.code, 1, "{nested}: {}", out.stderr);
        assert!(out.stderr.contains(found), "{nested}: {}", out.stderr);
        assert_eq!(job.read("args"), "", "{nested}: claude ran");
        assert_eq!(job.read("state/window"), "1000\n", "{nested}");
        assert_eq!(job.state(), ["window"], "{nested}");
        assert!(job.path("prompt.md").exists(), "{nested}: followed");
    }
}

#[test]
fn a_bad_run_leaves_the_window_where_it_was() {
    // (what is wrong, the file that says so, its text, what is kept to look at)
    let cases = [
        (
            "claude exits with an error",
            "claude-exit",
            "1",
            "two breaks",
        ),
        (
            "no result object",
            "reply",
            "Credit balance is too low",
            "Credit balance is too low",
        ),
        (
            "another object",
            "reply",
            r#"{"type":"assistant","subtype":"success","is_error":false,"result":"two breaks"}"#,
            "two breaks",
        ),
        (
            "an error result",
            "reply",
            r#"{"type":"result","subtype":"success","is_error":true,"result":"API Error"}"#,
            "API Error",
        ),
        (
            "the budget is spent",
            "reply",
            r#"{"type":"result","subtype":"error_max_budget_usd","is_error":false,"result":"half"}"#,
            "half",
        ),
        (
            "an empty result",
            "reply",
            r#"{"type":"result","subtype":"success","is_error":false,"result":" "}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":" "}"#,
        ),
        ("the check fails", "check-exit", "1", "two breaks"),
        ("the snapshot fails", "snapshot-exit", "1", ""),
    ];
    for (wrong, file, text, kept) in cases {
        let job = Job::new();
        write(&job.path("state/window"), "1000\n");
        write(&job.path(file), text);
        let out = job.run();
        assert_eq!(out.code, 1, "{wrong}: {}", out.stderr);
        assert!(out.stderr.contains("the window stays at 1000"), "{wrong}");
        assert_eq!(job.read("state/window"), "1000\n", "{wrong}");

        let (since, until) = job.windows()[0];
        assert_eq!(since, 1000, "{wrong}");
        let rejected = format!("{until}.rejected");
        if kept.is_empty() {
            assert_eq!(job.state(), ["window"], "{wrong}");
        } else {
            assert_eq!(
                job.state(),
                [rejected.clone(), "window".to_owned()],
                "{wrong}"
            );
            assert_eq!(job.read(&format!("state/{rejected}")), kept, "{wrong}");
        }

        job.reply(GOOD);
        for code in ["claude-exit", "snapshot-exit", "check-exit"] {
            write(&job.path(code), "0");
        }
        assert_eq!(job.run().code, 0, "{wrong}");
        assert_eq!(job.windows()[1].0, 1000, "{wrong}");
    }
}

#[test]
fn a_check_that_does_not_start_leaves_the_window() {
    let job = Job::new();
    write(&job.path("state/window"), "1000\n");
    std::fs::remove_file(job.path("check")).expect("remove the check");
    let out = job.run();
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert!(
        out.stderr.contains("the check did not start"),
        "{}",
        out.stderr
    );
    assert_eq!(job.read("state/window"), "1000\n");
}

#[test]
fn an_output_that_cannot_be_published_leaves_the_window() {
    let job = Job::new();
    write(&job.path("state/window"), "1000\n");
    // A directory that is not empty takes the output's name, so the rename fails.
    executable(
        &job.path("check"),
        "#!/bin/sh\nmkdir -p \"$(dirname \"$1\")/$2-$3.md/x\"\n",
    );
    assert_eq!(job.run().code, 2);
    assert_eq!(job.read("state/window"), "1000\n");
}

#[test]
fn a_run_during_another_is_refused() {
    let job = Job::new();
    write(
        &job.path("nested"),
        &format!(
            "rm \"$JOB/nested\"\n\"{}\" scheduled-run --state \"$JOB/state\" \
             --prompt \"$JOB/prompt.md\" --snapshot \"$JOB/snapshot\" --max-budget-usd 1 \
             2> \"$JOB/second\"\necho $? >> \"$JOB/second\"\n",
            env!("CARGO_BIN_EXE_claude-hooks")
        ),
    );
    assert_eq!(job.run().code, 0);
    let second = job.read("second");
    assert!(second.contains("another run holds the lock"), "{second}");
    assert!(second.ends_with("2\n"), "{second}");
    assert_eq!(job.windows().len(), 1);
}

#[test]
fn a_window_it_cannot_trust_stops_the_run() {
    for (window, reason) in [
        ("", "not a time"),
        ("yesterday\n", "not a time"),
        ("99999999999\n", "check the clock"),
    ] {
        let job = Job::new();
        write(&job.path("state/window"), window);
        let out = job.run();
        assert_eq!(out.code, 2, "{window:?}");
        assert!(out.stderr.contains(reason), "{window:?}: {}", out.stderr);
        assert_eq!(job.read("state/window"), window);
        assert_eq!(job.read("windows"), "", "{window:?}: the snapshot ran");
    }
}

#[test]
fn a_window_that_cannot_be_read_stops_the_run() {
    let job = Job::new();
    std::fs::create_dir_all(job.path("state/window")).expect("a directory");
    let out = job.run();
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(job.read("windows"), "", "the snapshot ran");
}

#[test]
fn a_missing_or_unknown_flag_prints_the_usage() {
    // The last two have every required flag, so only the unknown one can refuse them.
    let full = "--state s --prompt p --snapshot x --max-budget-usd 1";
    let typo: Vec<&str> = full.split(' ').chain(["--chek", "c"]).collect();
    let model: Vec<&str> = full.split(' ').chain(["--model", "m"]).collect();
    for args in [
        &["--state", "s", "--prompt", "p", "--snapshot", "x"][..],
        &["--tools", "Bash"],
        &["--state"],
        &typo,
        &model,
    ] {
        let out = run(hook("scheduled-run").args(args), "");
        assert_eq!(out.code, 2, "{args:?}");
        assert!(out.stderr.contains("usage:"), "{args:?}: {}", out.stderr);
    }
}
