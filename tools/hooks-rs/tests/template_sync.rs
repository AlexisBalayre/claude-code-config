mod common;
use common::{git, hook, run, write, Output, TempDir};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const LINES: &str = "one\ntwo\nthree\nfour\nfive\n";

/// A template tagged `template-v1`, and a copy of it on a branch with its lock committed.
struct Fixture {
    _dir: TempDir,
    template: PathBuf,
    copy: PathBuf,
}

fn init(repo: &Path) {
    std::fs::create_dir_all(repo).unwrap();
    git(repo, &["init", "-q", "-b", "main"]);
}

fn commit(repo: &Path) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "c"]);
}

fn fixture(name: &str, files: &[(&str, &str)]) -> Fixture {
    let dir = TempDir::new(name);
    let template = dir.path().join("template");
    let copy = dir.path().join("copy");
    init(&template);
    for (path, text) in files {
        write(&template.join(path), text);
    }
    commit(&template);
    git(&template, &["tag", "template-v1"]);
    init(&copy);
    for (path, text) in files {
        write(&copy.join(path), text);
    }
    let env = format!("TEMPLATE_REPO={}\n", template.display());
    write(&copy.join(".claude/project.env"), &env);
    write(
        &copy.join(".claude/template.lock"),
        "TEMPLATE_TAG=template-v1\n",
    );
    commit(&copy);
    git(&copy, &["checkout", "-q", "-b", "sync"]);
    Fixture {
        _dir: dir,
        template,
        copy,
    }
}

impl Fixture {
    fn release(&self) {
        commit(&self.template);
        git(&self.template, &["tag", "template-v2"]);
    }

    fn sync(&self, tag: &str) -> Output {
        run(hook("template-sync").arg(tag).current_dir(&self.copy), "")
    }

    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.copy.join(path)).ok()
    }
}

#[test]
fn a_clean_merge_keeps_local_edits_and_names_the_new_tag() {
    let repo = fixture(
        "sync-clean",
        &[("tools/a.sh", LINES), ("README.md", "readme\n")],
    );
    write(
        &repo.copy.join("tools/a.sh"),
        &LINES.replace("one", "local"),
    );
    commit(&repo.copy);
    let upstream = repo.template.join("tools/a.sh");
    write(&upstream, &LINES.replace("five", "upstream"));
    std::fs::set_permissions(&upstream, std::fs::Permissions::from_mode(0o755)).unwrap();
    write(&repo.template.join("tools/new"), "new\n");
    std::os::unix::fs::symlink("a.sh", repo.template.join("tools/link")).unwrap();
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let merged = repo.read("tools/a.sh").unwrap();
    assert_eq!(merged, "local\ntwo\nthree\nfour\nupstream\n");
    let mode = std::fs::metadata(repo.copy.join("tools/a.sh")).unwrap();
    assert_ne!(mode.permissions().mode() & 0o111, 0);
    assert_eq!(repo.read("tools/new").as_deref(), Some("new\n"));
    let link = std::fs::read_link(repo.copy.join("tools/link")).unwrap();
    assert_eq!(link, Path::new("a.sh"));
    // Outside TEMPLATE_HOME: vendored whole, unchanged files too, and the local one left alone.
    let vendored = repo.read("vendor/claude-code-config/README.md");
    assert_eq!(vendored.as_deref(), Some("readme\n"));
    let lock = repo.read(".claude/template.lock").unwrap();
    assert!(
        lock.starts_with("TEMPLATE_TAG=template-v2\nTEMPLATE_COMMIT="),
        "{lock}"
    );
}

#[test]
fn overlapping_edits_leave_conflict_markers_and_exit_1() {
    let repo = fixture("sync-conflict", &[("tools/a", LINES)]);
    write(&repo.copy.join("tools/a"), &LINES.replace("two", "local"));
    commit(&repo.copy);
    write(
        &repo.template.join("tools/a"),
        &LINES.replace("two", "upstream"),
    );
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert!(out.stdout.contains("CONFLICT tools/a"), "{}", out.stdout);
    let merged = repo.read("tools/a").unwrap();
    for part in [
        "<<<<<<< local\nlocal\n",
        "upstream\n>>>>>>> template template-v2\n",
    ] {
        assert!(merged.contains(part), "{merged}");
    }
    let lock = repo.read(".claude/template.lock").unwrap();
    assert!(lock.starts_with("TEMPLATE_TAG=template-v2\n"), "{lock}");
}

#[test]
fn a_file_removed_upstream_goes_unless_it_was_edited() {
    let files = [
        ("tools/same", "a\n"),
        ("tools/edited", "b\n"),
        ("tools/gone", "c\n"),
    ];
    let repo = fixture("sync-removed", &files);
    write(&repo.copy.join("tools/edited"), "mine\n");
    std::fs::remove_file(repo.copy.join("tools/gone")).unwrap();
    commit(&repo.copy);
    std::fs::remove_file(repo.template.join("tools/same")).unwrap();
    std::fs::remove_file(repo.template.join("tools/edited")).unwrap();
    write(&repo.template.join("tools/gone"), "changed\n");
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(repo.read("tools/same"), None);
    assert_eq!(repo.read("tools/edited").as_deref(), Some("mine\n"));
    assert_eq!(repo.read("tools/gone"), None);
    for said in [
        "removed tools/same",
        "kept tools/edited",
        "kept tools/gone deleted",
    ] {
        assert!(out.stdout.contains(said), "{}", out.stdout);
    }
}

#[test]
fn settings_json_is_printed_and_never_written() {
    let repo = fixture("sync-settings", &[(".claude/settings.json", "{}\n")]);
    write(&repo.template.join(".claude/settings.json"), "{\"a\": 1}\n");
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(repo.read(".claude/settings.json").as_deref(), Some("{}\n"));
    assert!(out.stdout.contains("+{\"a\": 1}"), "{}", out.stdout);
}

#[test]
fn a_local_link_is_never_written_through() {
    let repo = fixture("sync-link", &[("tools/dir/a", "a\n"), ("tools/b", "b\n")]);
    let outside = repo.copy.parent().unwrap().join("outside");
    write(&outside.join("a"), "a\n");
    std::fs::remove_dir_all(repo.copy.join("tools/dir")).unwrap();
    std::os::unix::fs::symlink(&outside, repo.copy.join("tools/dir")).unwrap();
    std::fs::remove_file(repo.copy.join("tools/b")).unwrap();
    std::os::unix::fs::symlink(outside.join("a"), repo.copy.join("tools/b")).unwrap();
    commit(&repo.copy);
    write(&repo.template.join("tools/dir/a"), "new\n");
    write(&repo.template.join("tools/b"), "new\n");
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert_eq!(std::fs::read_to_string(outside.join("a")).unwrap(), "a\n");
}

#[test]
fn it_refuses_what_would_lose_work_or_trust_a_moved_tag() {
    let repo = fixture("sync-refuse", &[("tools/a", "a\n")]);
    repo.release();
    let refused = |tag: &str, why: &str| {
        let out = repo.sync(tag);
        assert_eq!(out.code, 2, "{why}: {}", out.stdout);
        assert!(out.stderr.contains(why), "{why}: {}", out.stderr);
    };
    refused("-x", "is not a tag or a commit");
    refused("a:b", "is not a tag or a commit");

    write(&repo.copy.join("untracked"), "x");
    refused("template-v2", "commit or remove your changes");
    std::fs::remove_file(repo.copy.join("untracked")).unwrap();

    git(&repo.copy, &["checkout", "-q", "main"]);
    refused("template-v2", "not on main");
    git(&repo.copy, &["checkout", "-q", "sync"]);

    let moved = "TEMPLATE_TAG=template-v1\nTEMPLATE_COMMIT=0000\n";
    write(&repo.copy.join(".claude/template.lock"), moved);
    commit(&repo.copy);
    refused("template-v2", "moved the tag");

    std::fs::remove_file(repo.copy.join(".claude/template.lock")).unwrap();
    commit(&repo.copy);
    refused("template-v2", "TEMPLATE_TAG=");
}
