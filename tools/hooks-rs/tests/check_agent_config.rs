mod common;

use common::{git, hook, run, write, Output, TempDir};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

const BROKEN: &str = "if true; then\n";
const OK: &str = "echo ok\n";
// A doc with `paths:`, and the symlink target its rule must have.
const SCOPED: &str = "---\npaths:\n  - \"src/**\"\n---\n\n# Core\n";
const UNSCOPED: &str = "# Core\n\n- a list item, outside any frontmatter\n";
const BODY_LIST: &str = "---\nname: core\n---\n\n# Core\n\n- a list item\n";
const TARGET: &str = "../../docs/conventions/core.md";
const RULE: &str = ".claude/rules/core-conventions.md";

struct Repo(TempDir);

impl Repo {
    fn new(test: &str) -> Repo {
        let repo = Repo(TempDir::new(test));
        git(repo.0.path(), &["init", "-q", "r"]);
        repo.commit(&[("README.md", "base\n")]);
        repo
    }

    /// A repository whose last commit holds `next`, on top of one holding `earlier`.
    fn changed(test: &str, earlier: &[(&str, &str)], next: &[(&str, &str)]) -> (Repo, Output) {
        let repo = Repo::new(test);
        if !earlier.is_empty() {
            repo.commit(earlier);
        }
        repo.commit(next);
        let out = repo.check();
        (repo, out)
    }

    fn dir(&self) -> PathBuf {
        self.0.path().join("r")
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

    fn check(&self) -> Output {
        run(
            hook("check-agent-config")
                .args(["HEAD^1", "HEAD"])
                .current_dir(self.dir()),
            "",
        )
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
    let out = repo.check();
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
        let out = repo.check();
        match failure {
            None => assert_eq!(out.code, 0, "{name}: {}", out.stderr),
            Some(failure) => {
                assert_eq!(out.code, 1, "{name}: {}", out.stderr);
                assert_eq!(
                    out.stderr,
                    format!("check-agent-config: {failure}\ncheck-agent-config: 1 failure(s)\n"),
                    "{name}"
                );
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
    let out = repo.check();
    assert_eq!(out.code, 1);
    assert!(
        out.stderr
            .contains(".claude/rules/gone-conventions.md names no docs/conventions/gone.md"),
        "{}",
        out.stderr
    );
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
