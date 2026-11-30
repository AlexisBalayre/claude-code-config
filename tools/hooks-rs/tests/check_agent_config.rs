mod common;

use common::{git, hook, run, write, Output, TempDir};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

const BROKEN: &str = "if true; then\n";
const OK: &str = "echo ok\n";
const LT: &str = ".claude/skills/setup-agent-env/lead-tools";
// A doc with `paths:`, and the symlink target its rule must have.
const SCOPED: &str = "---\npaths:\n  - \"src/**\"\n---\n\n# Core\n";
const UNSCOPED: &str = "# Core\n\n- a list item, outside any frontmatter\n";
const BODY_LIST: &str = "---\nname: core\n---\n\n# Core\n\n- a list item\n";
const TARGET: &str = "../../docs/conventions/core.md";
const RULE: &str = ".claude/rules/core-conventions.md";
// The fixture's own harness: each run appends this line to $MARK.
const HELD: &str = "held=\n";

struct Repo(TempDir);

impl Repo {
    fn new(test: &str) -> Repo {
        let repo = Repo(TempDir::new(test));
        git(repo.0.path(), &["init", "-q", "r"]);
        let mark =
            "echo \"held=${GATE_LOCK_HELD:-}${AGENT_REPO:-}${AGENT_GH_REPO:-}\" >>\"$MARK\"\n";
        repo.commit(&[
            ("README.md", "base\n"),
            (&format!("{LT}/mark.test.sh"), mark),
        ]);
        repo
    }

    /// A repository whose last commit holds `next`, on top of one holding `earlier`.
    fn changed(test: &str, earlier: &[(&str, &str)], next: &[(&str, &str)]) -> (Repo, Output) {
        let repo = Repo::new(test);
        if !earlier.is_empty() {
            repo.commit(earlier);
        }
        repo.commit(next);
        let out = repo.check(&[]);
        (repo, out)
    }

    fn dir(&self) -> PathBuf {
        self.0.path().join("r")
    }

    fn mark_file(&self) -> PathBuf {
        self.0.path().join("mark")
    }

    fn commit(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            write(&self.dir().join(path), text);
        }
        git(&self.dir(), &["add", "-A"]);
        git(&self.dir(), &["commit", "-qm", "next"]);
    }

    fn link_rule(&self, rule: &str, target: &str) {
        let rule = self.dir().join(rule);
        fs::create_dir_all(rule.parent().expect("a parent directory")).expect("create parents");
        symlink(target, rule).expect("link the rule");
    }

    /// A harness that appends its own name to $MARK, then runs `extra`.
    fn harness(&self, path: &str, extra: &str) {
        let name = path.rsplit('/').next().unwrap_or(path);
        write(
            &self.dir().join(path),
            &format!("echo {name} >>\"$MARK\"\n{extra}\n"),
        );
    }

    fn command(&self, flags: &[&str]) -> std::process::Command {
        let _ = fs::remove_file(self.mark_file());
        let mut command = hook("check-agent-config");
        command
            .args(flags)
            .args(["HEAD^1", "HEAD"])
            .current_dir(self.dir());
        command.env("MARK", self.mark_file());
        command
    }

    fn check(&self, flags: &[&str]) -> Output {
        run(&mut self.command(flags), "")
    }

    /// What the harnesses of the last check wrote, one line per run.
    fn mark(&self) -> String {
        fs::read_to_string(self.mark_file()).unwrap_or_default()
    }

    /// Commit one file, run with --affected and return the sorted names of the harnesses that ran.
    fn affected_by(&self, path: &str, text: &str) -> Vec<String> {
        self.commit(&[(path, text)]);
        let out = self.check(&["--affected"]);
        assert_eq!(out.code, 0, "{path}: {}", out.stderr);
        let mut ran: Vec<String> = self.mark().lines().map(String::from).collect();
        ran.sort();
        ran
    }
}

#[test]
fn fails_on_a_changed_script_with_a_syntax_error() {
    let (_repo, out) = Repo::changed("broken", &[], &[("a.sh", BROKEN)]);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr
            .contains("check-agent-config: bash -n failed on a.sh"),
        "{}",
        out.stderr
    );
}

#[test]
fn passes_a_broken_script_the_range_leaves_unchanged() {
    let (_repo, out) = Repo::changed(
        "unchanged",
        &[("a.sh", BROKEN)],
        &[("README.md", "edited\n")],
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn passes_a_deleted_script() {
    let repo = Repo::new("deleted");
    repo.commit(&[("gone.sh", OK)]);
    fs::remove_file(repo.dir().join("gone.sh")).expect("delete the script");
    repo.commit(&[]);
    let out = repo.check(&[]);
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn reports_every_broken_script() {
    let (_repo, out) = Repo::changed("two-broken", &[], &[("a.sh", BROKEN), ("b.sh", BROKEN)]);
    assert_eq!(out.code, 1);
    assert_eq!(
        out.stderr.matches("bash -n failed").count(),
        2,
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.ends_with("check-agent-config: 2 failure(s)\n"),
        "{}",
        out.stderr
    );
}

// Each row commits one conventions doc and its rule, then a change that touches neither: drift
// fails every run.
#[test]
fn fails_when_a_conventions_doc_and_its_rule_drift_apart() {
    let unlinked = format!("{RULE} must be a symlink to {TARGET}");
    let unwanted = format!("docs/conventions/core.md has no paths:, so {RULE} must not exist");
    // name, the doc, the rule's symlink target, the failure.
    let rows: [(&str, &str, Option<&str>, Option<&str>); 7] = [
        ("linked", SCOPED, Some(TARGET), None),
        ("no-link", SCOPED, None, Some(&unlinked)),
        (
            "wrong-link",
            SCOPED,
            Some("../../README.md"),
            Some(&unlinked),
        ),
        ("no-paths", UNSCOPED, Some(TARGET), Some(&unwanted)),
        ("no-paths-no-rule", UNSCOPED, None, None),
        ("body-list", BODY_LIST, Some(TARGET), Some(&unwanted)),
        ("body-list-no-rule", BODY_LIST, None, None),
    ];
    for (name, doc, link, failure) in rows {
        let repo = Repo::new(&format!("rules-{name}"));
        if let Some(target) = link {
            repo.link_rule(RULE, target);
        }
        repo.commit(&[("docs/conventions/core.md", doc)]);
        repo.commit(&[("README.md", "edited\n")]);
        for flags in [&[][..], &["--affected"]] {
            let out = repo.check(flags);
            match failure {
                None => assert_eq!(out.code, 0, "{name}: {}", out.stderr),
                Some(failure) => {
                    assert_eq!(out.code, 1, "{name}: {}", out.stderr);
                    assert_eq!(
                        out.stderr,
                        format!(
                            "check-agent-config: {failure}\ncheck-agent-config: 1 failure(s)\n"
                        ),
                        "{name}"
                    );
                }
            }
        }
    }
}

#[test]
fn fails_on_a_copy_in_place_of_the_rule_symlink() {
    let files = [("docs/conventions/core.md", SCOPED), (RULE, SCOPED)];
    let (_repo, out) = Repo::changed("rules-copy", &[], &files);
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("must be a symlink"), "{}", out.stderr);
}

#[test]
fn fails_on_a_rule_that_names_no_conventions_doc() {
    let repo = Repo::new("rules-orphan");
    repo.link_rule(".claude/rules/gone-conventions.md", "../../docs/gone.md");
    repo.commit(&[(".claude/rules/README.md", "text\n")]);
    let out = repo.check(&[]);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr
            .contains(".claude/rules/gone-conventions.md names no docs/conventions/gone.md"),
        "{}",
        out.stderr
    );
}

#[test]
fn runs_no_harness_for_a_change_outside_the_lead_tools() {
    let rows = [
        ("markdown", "docs/a.md"),
        ("workflow", ".github/workflows/ci.yml"),
        ("script", "setup.sh"),
        ("stray-harness", "tools/x.test.sh"),
        ("skill", ".claude/skills/setup-agent-env/SKILL.md"),
    ];
    for (test, path) in rows {
        let (repo, out) = Repo::changed(test, &[], &[(path, OK)]);
        assert_eq!(out.code, 0, "{path}: {}", out.stderr);
        assert_eq!(repo.mark(), "", "{path}");
    }
}

#[test]
fn runs_the_harnesses_for_a_lead_tools_or_params_change() {
    let readme = format!("{LT}/README.md");
    let params = ".claude/skills/setup-agent-env/params/repo.env";
    for (test, path) in [("lead-only", readme.as_str()), ("lead-params", params)] {
        let (repo, out) = Repo::changed(test, &[], &[(path, "X=1\n")]);
        assert_eq!(out.code, 0, "{path}: {}", out.stderr);
        assert_eq!(repo.mark(), HELD, "{path}");
    }
}

#[test]
fn fails_on_a_failing_harness_and_prints_its_output() {
    let path = format!("{LT}/fail.test.sh");
    let fail = (path.as_str(), "echo first\necho second >&2\nexit 1\n");
    let trigger = format!("{LT}/README.md");
    let (_repo, out) = Repo::changed("failing", &[fail], &[(&trigger, "text\n")]);
    assert_eq!(out.code, 1);
    let failed = out
        .stderr
        .find(&format!("check-agent-config: {path} failed ("));
    let body = &out.stderr[failed.expect("the failure line")..];
    assert!(
        body.contains("s):\n    first\n    second\n"),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.ends_with("check-agent-config: 1 failure(s)\n"),
        "{}",
        out.stderr
    );
}

// Three harnesses that each wait for the other two to start pass only when they run at once.
#[test]
fn runs_harnesses_at_once_and_prints_them_in_harness_order() {
    let repo = Repo::new("parallel");
    let seen = |name: &str| repo.0.path().join(name).display().to_string();
    let (a, b, c) = (seen("a"), seen("b"), seen("c"));
    let mut files = Vec::new();
    for name in ["a", "b", "c"] {
        let script = format!(
            "touch '{}'; for _ in $(seq 50); do [ -e '{a}' ] && [ -e '{b}' ] && [ -e '{c}' ] && exit 0; \
             sleep 0.1; done; exit 1\n",
            seen(name)
        );
        files.push((format!("{LT}/{name}.test.sh"), script));
    }
    files.push((format!("{LT}/z.test.sh"), "exit 1\n".into()));
    // Sorts first and finishes last, so a print in completion order puts it out of place.
    files.push((format!("{LT}/0.test.sh"), "sleep 1\nexit 1\n".into()));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    repo.commit(&files);
    let out = repo.check(&[]);
    assert_eq!(out.code, 1);
    let names = |text: &str, verdict: &str| -> Vec<String> {
        text.lines()
            .filter(|line| line.contains(verdict))
            .filter_map(|line| line.strip_prefix(&format!("check-agent-config: {LT}/")))
            .map(|line| line.split(' ').next().unwrap_or_default().to_owned())
            .collect()
    };
    assert_eq!(
        names(&out.stdout, " passed ("),
        ["a.test.sh", "b.test.sh", "c.test.sh", "mark.test.sh"],
        "{}{}",
        out.stdout,
        out.stderr
    );
    assert_eq!(
        names(&out.stderr, " failed ("),
        ["0.test.sh", "z.test.sh"],
        "{}",
        out.stderr
    );
    assert!(
        out.stdout.lines().all(|line| line.ends_with("s)")),
        "{}",
        out.stdout
    );
}

#[test]
fn keeps_the_gate_lock_and_the_lead_overrides_out_of_the_harnesses() {
    let repo = Repo::new("held-env");
    repo.commit(&[(&format!("{LT}/h.sh"), OK)]);
    let mut command = repo.command(&[]);
    command
        .env("GATE_LOCK_HELD", "4242")
        .env("AGENT_REPO", "/real")
        .env("AGENT_GH_REPO", "o/r");
    assert_eq!(run(&mut command, "").code, 0);
    assert_eq!(repo.mark(), HELD);
}

// --affected, verify's run, keeps only the harnesses the range can affect.
#[test]
fn keeps_only_the_affected_harnesses() {
    let repo = Repo::new("affected");
    repo.harness(&format!("{LT}/a.test.sh"), "");
    repo.harness(&format!("{LT}/pre-push.test.sh"), "");
    repo.harness(&format!("{LT}/b.test.sh"), ": lib.sh");
    repo.harness(&format!("{LT}/c.test.sh"), "");
    repo.commit(&[(&format!("{LT}/c.test.mjs"), "// helper.sh\n")]);

    let every = [
        "a.test.sh",
        "b.test.sh",
        "c.test.sh",
        "held=",
        "pre-push.test.sh",
    ];
    let rows: [(String, &str, &[&str]); 6] = [
        (format!("{LT}/a.sh"), OK, &["a.test.sh"]),
        (
            format!("{LT}/pre-push"),
            "#!/bin/bash\necho ok\n",
            &["pre-push.test.sh"],
        ),
        (format!("{LT}/lib.sh"), OK, &["b.test.sh"]),
        (format!("{LT}/helper.sh"), OK, &["c.test.sh"]),
        (
            ".claude/skills/setup-agent-env/params/repo.env".into(),
            "X=2\n",
            &every,
        ),
        (format!("{LT}/other.sh"), OK, &[]),
    ];
    for (path, text, want) in rows {
        assert_eq!(repo.affected_by(&path, text), want, "{path}");
    }
    let harness = format!("{LT}/b.test.sh");
    assert_eq!(
        repo.affected_by(&harness, "echo b.test.sh >>\"$MARK\"\n"),
        ["b.test.sh"]
    );

    repo.commit(&[(&format!("{LT}/a.sh"), "echo again\n")]);
    assert_eq!(repo.check(&[]).code, 0);
    assert!(
        repo.mark().contains("b.test.sh\n"),
        "without --affected every harness runs"
    );
}

// Five harnesses, four at a time: the one with the shortest last time starts alone, after the
// rest. z has no time yet, so it must count as the longest, not as 0.
#[test]
fn starts_the_longest_harness_first_and_records_each_time() {
    let repo = Repo::new("times");
    for name in ["a", "b", "c", "mark", "z"] {
        repo.harness(&format!("{LT}/{name}.test.sh"), "sleep 2");
    }
    repo.commit(&[]);
    let times = repo.dir().join(".git/check-agent-config.times");
    let time_file = |name: &str| times.join(format!("{LT}/{name}.test.sh").replace('/', "_"));
    for (name, secs) in [("a", "2\n"), ("b", "4\n"), ("c", "3\n"), ("mark", "1\n")] {
        write(&time_file(name), secs);
    }
    repo.commit(&[(&format!("{LT}/ok.sh"), OK)]);
    assert_eq!(repo.check(&[]).code, 0);
    assert_eq!(
        repo.mark().lines().last(),
        Some("mark.test.sh"),
        "{}",
        repo.mark()
    );
    let recorded = fs::read_to_string(time_file("z")).unwrap_or_default();
    assert!(recorded.trim_end().parse::<u64>().is_ok(), "{recorded:?}");
}

#[test]
fn asks_for_both_revisions() {
    let repo = Repo::new("usage");
    let out = run(
        hook("check-agent-config")
            .arg("HEAD")
            .current_dir(repo.dir()),
        "",
    );
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.starts_with("check-agent-config: usage: "),
        "{}",
        out.stderr
    );
}
