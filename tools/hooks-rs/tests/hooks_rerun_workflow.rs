mod common;
use common::{
    executable, hooks_workflow, isolated, path_with, run, step_script, write, Output, TempDir,
};
use serde_json::{json, Value};
use std::path::Path;

/// What GitHub writes on a job that ended before it got a machine.
const NO_MACHINE: &str =
    "The job was not acquired by Runner of type hosted even after multiple attempts";

const STEP: &str = "Rerun the job that got no machine";

fn workflow() -> String {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/hooks-rs-rerun.yml");
    std::fs::read_to_string(path).expect("read the rerun workflow")
}

fn job(name: &str, conclusion: &str, runner: u64, steps: usize) -> Value {
    let id = if name == "Hooks" { 10 } else { 11 };
    json!({"id": id, "name": name, "conclusion": conclusion, "runner_id": runner,
           "steps": vec![json!({}); steps]})
}

/// What the API answers about one run, which a test edits before the script reads it.
struct Run {
    attempt: u64,
    jobs: Vec<Value>,
    annotations: Vec<&'static str>,
    run: Value,
    newer: Vec<Value>,
    /// The newer runs of the second listing on, when they differ.
    later: Option<Vec<Value>>,
    /// The reply the API refuses, or "" for none.
    fails: &'static str,
    /// Whether it serves that reply from the second call on.
    once: bool,
}

impl Run {
    /// Run 7, whose macOS job got no machine while the other jobs passed.
    fn no_machine() -> Run {
        Run {
            attempt: 1,
            jobs: vec![
                job("Hooks", "success", 5, 9),
                job("Sandbox (macOS)", "cancelled", 0, 0),
            ],
            annotations: vec!["The macOS queue is long.", NO_MACHINE],
            run: json!({"run_attempt": 1, "status": "completed", "head_sha": "abc",
                        "head_branch": "feature/x", "pull_requests": [{"head": {"sha": "abc"}}]}),
            newer: vec![],
            later: None,
            fails: "",
            once: false,
        }
    }

    /// Run the workflow's script against a `gh` that serves these answers, and return what it
    /// printed and the calls it made.
    fn answer(&self) -> (Output, String) {
        let tmp = TempDir::new("rerun");
        let dir = tmp.path().join("gh");
        let fixture = |name: &str, value: Value| write(&dir.join(name), &value.to_string());
        fixture("jobs", json!({"jobs": self.jobs}));
        let annotations: Vec<_> = self
            .annotations
            .iter()
            .map(|message| json!({"message": message}))
            .collect();
        fixture("annotations", json!(annotations));
        fixture("run", self.run.clone());
        let listing = |newer: &[Value]| {
            let mut runs = vec![json!({"id": 7, "conclusion": "failure"})];
            runs.extend_from_slice(newer);
            json!({"workflow_runs": runs})
        };
        fixture("runs", listing(&self.newer));
        if let Some(later) = &self.later {
            fixture("later", listing(later));
        }
        executable(
            &tmp.path().join("bin/sleep"),
            &format!(
                "#!/bin/sh\nprintf 'sleep %s\\n' \"$*\" >> '{}/calls'\n",
                dir.display()
            ),
        );
        let script = format!(
            r#"#!/bin/sh
cd '{}' || exit 1
printf '%s\n' "$*" >> calls
case "$*" in
  "api repos/o/r/actions/runs/7/attempts/{}/jobs?per_page=100") file=jobs ;;
  "api repos/o/r/check-runs/11/annotations") file=annotations ;;
  "api repos/o/r/actions/runs/7") file=run ;;
  "api --method GET repos/o/r/actions/workflows/hooks-rs.yml/runs -f branch=feature/x -f per_page=100") file=runs ;;
  "run rerun --job 11") exit 0 ;;
  *) echo "unexpected: gh $*" >&2; exit 1 ;;
esac
if [ "$file" = '{}' ] && {{ [ '{}' = false ] || [ ! -f refused ]; }}; then
  : > refused
  echo '{{"message":"Server Error"}}'
  exit 1
fi
cat "$file"
[ "$file" != runs ] || [ ! -f later ] || mv later runs
"#,
            dir.display(),
            self.attempt,
            self.fails,
            self.once
        );
        executable(&tmp.path().join("bin/gh"), &script);
        let out = run(
            isolated("bash")
                .args(["-c", &step_script(&workflow(), STEP)])
                .env("PATH", path_with(&[&tmp.path().join("bin")]))
                .env("GH_REPO", "o/r")
                .env("RUN_ID", "7")
                .env("ATTEMPT", self.attempt.to_string())
                .env("LIMIT", "15"),
            "",
        );
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap_or_default();
        (out, calls)
    }

    fn reruns(&self) -> bool {
        let (out, calls) = self.answer();
        assert_eq!(out.code, 0, "{}{calls}", out.text());
        calls.lines().any(|call| call == "run rerun --job 11")
    }
}

#[test]
fn a_job_that_got_no_machine_is_rerun() {
    assert!(Run::no_machine().reruns());
    // A rerun of one job may list no other.
    let mut alone = Run::no_machine();
    alone.jobs.remove(0);
    assert!(alone.reruns());
    let mut skipped = Run::no_machine();
    skipped.jobs.push(job("Sandbox scope", "skipped", 0, 0));
    assert!(skipped.reruns());
    let mut unnamed = Run::no_machine();
    unnamed.jobs[1]["runner_id"] = json!(null);
    assert!(unnamed.reruns());
}

#[test]
fn a_failed_test_is_never_rerun() {
    for jobs in [
        // The tests failed on a Mac.
        vec![job("Sandbox (macOS)", "failure", 5, 6)],
        // They failed on Linux, beside a Mac job that got no machine.
        vec![
            job("Hooks", "failure", 5, 9),
            job("Sandbox (macOS)", "cancelled", 0, 0),
        ],
        // Each part of the signature alone: not cancelled, a runner, a step.
        vec![job("Sandbox (macOS)", "failure", 0, 0)],
        vec![job("Sandbox (macOS)", "cancelled", 5, 0)],
        vec![job("Sandbox (macOS)", "cancelled", 0, 3)],
        // The Mac job listed first, beside a failed one.
        vec![
            job("Sandbox (macOS)", "cancelled", 0, 0),
            job("Hooks", "failure", 5, 9),
        ],
        // Another job got none.
        vec![job("Hooks", "cancelled", 0, 0)],
    ] {
        let mut run = Run::no_machine();
        run.jobs = jobs;
        assert!(!run.reruns(), "{:?}", run.jobs);
    }
}

#[test]
fn a_job_cancelled_by_hand_is_not_rerun() {
    let mut run = Run::no_machine();
    run.annotations = vec!["The run was canceled by @someone."];
    assert!(!run.reruns());
}

#[test]
fn the_tries_are_limited() {
    for (attempt, wanted) in [(14, true), (15, false), (16, false)] {
        let mut run = Run::no_machine();
        run.attempt = attempt;
        run.run["run_attempt"] = json!(attempt);
        assert_eq!(run.reruns(), wanted, "attempt {attempt}");
    }
}

#[test]
fn a_run_that_is_no_longer_the_one_to_judge_is_left_alone() {
    for (key, value) in [
        // Rerun by hand since, or running again.
        ("run_attempt", json!(2)),
        ("status", json!("in_progress")),
        // The PR moved, or closed: GitHub then lists none on the run.
        ("pull_requests", json!([{"head": {"sha": "def"}}])),
        ("pull_requests", json!([])),
    ] {
        let mut run = Run::no_machine();
        run.run[key] = value.clone();
        assert!(!run.reruns(), "{key}: {value}");
    }
    for conclusion in [json!(null), json!("success")] {
        let mut run = Run::no_machine();
        run.newer = vec![json!({"id": 8, "conclusion": conclusion})];
        assert!(!run.reruns(), "a newer run: {conclusion}");
    }
    // A description edit's run, and an earlier run of the branch.
    for other in [
        json!({"id": 8, "conclusion": "skipped"}),
        json!({"id": 6, "conclusion": "failure"}),
    ] {
        let mut run = Run::no_machine();
        run.newer = vec![other.clone()];
        assert!(run.reruns(), "{other}");
    }
}

#[test]
fn an_unfinished_newer_run_is_waited_for() {
    let sleeps = |run: &Run| {
        let calls = run.answer().1;
        calls.lines().filter(|call| *call == "sleep 10").count()
    };
    let mut run = Run::no_machine();
    run.newer = vec![json!({"id": 8, "conclusion": null})];
    assert_eq!(sleeps(&run), 6);
    run.later = Some(vec![json!({"id": 8, "conclusion": "skipped"})]);
    assert!(run.reruns());
    assert_eq!(sleeps(&run), 1);
}

#[test]
fn a_read_that_fails_once_is_tried_again() {
    for reply in ["jobs", "annotations", "run", "runs"] {
        let mut run = Run::no_machine();
        run.fails = reply;
        run.once = true;
        assert!(run.reruns(), "{reply}");
    }
}

/// An unread reply must not pass for an empty one: with no list of runs, the rerun could cancel a
/// newer one.
#[test]
fn a_read_that_fails_twice_reruns_nothing_and_is_red() {
    for reply in ["jobs", "annotations", "run", "runs"] {
        let mut run = Run::no_machine();
        run.fails = reply;
        let (out, calls) = run.answer();
        assert_ne!(out.code, 0, "{reply}: {}{calls}", out.text());
        assert!(!calls.contains("run rerun"), "{reply}: {calls}");
        // The last call is the refused one: made twice, with a pause between.
        let lines: Vec<_> = calls.lines().collect();
        let last = lines[lines.len() - 1];
        assert_eq!(lines[lines.len() - 3..], [last, "sleep 5", last], "{reply}");
        assert_eq!(
            lines.iter().filter(|call| **call == last).count(),
            2,
            "{reply}"
        );
    }
}

/// The token can write, and the run it reads comes from a PR.
#[test]
fn the_rerun_has_only_its_permissions_and_runs_nothing_of_the_pr() {
    let workflow = workflow();
    assert!(workflow.contains("\npermissions:\n  actions: write\n  checks: read\n\njobs:\n"));
    assert_eq!(workflow.matches("permissions:").count(), 1);
    assert!(!workflow.lines().any(|line| line.contains("uses:")));
    // `workflows: [Hooks]` above goes by that workflow's name.
    assert!(hooks_workflow().starts_with("name: Hooks\n"));
    // The script's tests set these themselves, so their sources are pinned here.
    assert!(workflow.contains(concat!(
        "          GH_TOKEN: ${{ github.token }}\n",
        "          GH_REPO: ${{ github.repository }}\n",
        "          RUN_ID: ${{ github.event.workflow_run.id }}\n",
        "          ATTEMPT: ${{ github.event.workflow_run.run_attempt }}\n",
    )));
    assert!(workflow.contains("\n          LIMIT: \"15\"\n"));
    // A branch name is PR text: no expression is written into the script.
    assert!(!step_script(&workflow, STEP).contains("${{"));
    assert!(workflow.contains("      github.event.workflow_run.conclusion == 'failure' &&\n      github.event.workflow_run.path == '.github/workflows/hooks-rs.yml' &&\n      github.event.workflow_run.event == 'pull_request'\n"));
    assert!(workflow.contains("    workflows: [Hooks]\n    types: [completed]\n"));
}
