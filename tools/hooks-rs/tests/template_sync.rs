mod common;
use common::{
    executable, git, hook, path_with, run, sandbox_refuses, write, Output, Refused, TempDir,
};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const LINES: &str = "one\ntwo\nthree\nfour\nfive\n";

/// A template tagged `template-v1`, and a copy of it on a branch with its lock committed.
struct Fixture {
    dir: TempDir,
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
        dir,
        template,
        copy,
    }
}

impl Fixture {
    fn release(&self) {
        commit(&self.template);
        git(&self.template, &["tag", "template-v2"]);
    }

    fn command(&self, tag: &str) -> std::process::Command {
        let mut command = hook("template-sync");
        // The store the template is read in goes under the state folder.
        command
            .arg(tag)
            .env("AGENT_WORK", self.dir.path().join("work"));
        command
    }

    fn sync(&self, tag: &str) -> Output {
        run(self.command(tag).current_dir(&self.copy), "")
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
    // No file it never writes changed, so it prints no diff.
    assert!(!out.stdout.contains("never written"), "{}", out.stdout);
    assert!(!out.stdout.contains("+upstream"), "{}", out.stdout);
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

/// The binary reads the worker templates and the lead's board at their template path, ahead of the
/// vendored copy, so a sync must update the root copy that lookup prefers, not only `vendor/`.
/// The architecture page is linked by its template path, so it keeps it too.
#[test]
fn a_sync_updates_the_root_copy_of_the_worker_templates_and_the_board_in_place() {
    let files = [
        ("plugins/guards/worker/worker-prompt.md", "old\n"),
        ("plugins/lead-board/README.md", "old\n"),
        ("docs/explanation/claude-directory.md", "old\n"),
        ("plugins/core/README.md", "old\n"),
    ];
    let repo = fixture("sync-plugin-homes", &files);
    for (path, _) in files {
        write(&repo.template.join(path), "new\n");
    }
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    for path in [
        "plugins/guards/worker/worker-prompt.md",
        "plugins/lead-board/README.md",
        "docs/explanation/claude-directory.md",
    ] {
        assert_eq!(repo.read(path).as_deref(), Some("new\n"), "{path}");
        let vendored = format!("vendor/claude-code-config/{path}");
        assert_eq!(repo.read(&vendored), None, "{vendored}");
    }
    // Any other plugin file stays vendored: its root copy is the owner's.
    assert_eq!(
        repo.read("plugins/core/README.md").as_deref(),
        Some("old\n")
    );
    let vendored = repo.read("vendor/claude-code-config/plugins/core/README.md");
    assert_eq!(vendored.as_deref(), Some("new\n"));
}

/// The sync that brings a new `HOME` entry runs the old binary, which vendors its files: the next
/// one must move them to their path, or the vendored copy the lookup still reads never changes.
#[test]
fn a_sync_moves_a_vendored_copy_of_a_home_path_to_that_path() {
    let files = [
        ("plugins/guards/worker/changed", LINES),
        ("plugins/guards/worker/unchanged", "same\n"),
    ];
    let repo = fixture("sync-rehome", &files);
    let vendor = "vendor/claude-code-config";
    for (path, _) in files {
        let vendored = repo.copy.join(vendor).join(path);
        std::fs::create_dir_all(vendored.parent().unwrap()).unwrap();
        std::fs::rename(repo.copy.join(path), vendored).unwrap();
    }
    let edited = repo.copy.join(vendor).join("plugins/guards/worker/changed");
    write(&edited, &LINES.replace("one", "local"));
    commit(&repo.copy);
    let upstream = repo.template.join("plugins/guards/worker/changed");
    write(&upstream, &LINES.replace("five", "upstream"));
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let changed = repo.read("plugins/guards/worker/changed");
    assert_eq!(
        changed.as_deref(),
        Some("local\ntwo\nthree\nfour\nupstream\n")
    );
    let unchanged = repo.read("plugins/guards/worker/unchanged");
    assert_eq!(unchanged.as_deref(), Some("same\n"));
    assert!(!repo.copy.join(vendor).join("plugins").exists());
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
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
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
    // `tools/c` is listed after the link `tools/b`, whose blob is not to be paired with it.
    let files = [
        ("tools/dir/a", "a\n"),
        ("tools/b", "b\n"),
        ("tools/c", "c\n"),
    ];
    let repo = fixture("sync-link", &files);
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
    let kept = std::fs::read_link(repo.copy.join("tools/b")).unwrap();
    assert_eq!(kept, outside.join("a"));
    assert!(
        out.stdout.contains("kept tools/b: a link"),
        "{}",
        out.stdout
    );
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

fn ok(out: &Output) {
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
}

/// The stdout of a git call that may fail.
fn said(repo: &Path, args: &[&str]) -> String {
    let out = common::isolated("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_case_only_rename_keeps_the_file() {
    let repo = fixture("sync-case", &[("tools/readme", "a\n")]);
    git(
        &repo.template,
        &["mv", "-f", "tools/readme", "tools/README"],
    );
    repo.release();

    ok(&repo.sync("template-v2"));

    assert_eq!(repo.read("tools/README").as_deref(), Some("a\n"));
}

#[test]
fn a_folder_that_became_a_file_is_written() {
    let repo = fixture("sync-dir-file", &[("tools/x/y", "a\n")]);
    std::fs::remove_dir_all(repo.template.join("tools/x")).unwrap();
    write(&repo.template.join("tools/x"), "file\n");
    repo.release();

    ok(&repo.sync("template-v2"));

    assert_eq!(repo.read("tools/x").as_deref(), Some("file\n"));
}

#[test]
fn a_second_sync_reads_the_lock_the_first_wrote() {
    let repo = fixture("sync-twice", &[("tools/a", "a\n")]);
    write(&repo.template.join("tools/a"), "b\n");
    repo.release();
    ok(&repo.sync("template-v2"));
    commit(&repo.copy);
    write(&repo.template.join("tools/a"), "c\n");
    commit(&repo.template);
    git(&repo.template, &["tag", "-a", "-m", "v3", "template-v3"]);

    ok(&repo.sync("template-v3"));

    assert_eq!(repo.read("tools/a").as_deref(), Some("c\n"));
    let id = said(&repo.template, &["rev-parse", "template-v3^{commit}"]);
    let lock = format!("TEMPLATE_TAG=template-v3\nTEMPLATE_COMMIT={id}\n");
    assert_eq!(repo.read(".claude/template.lock"), Some(lock));
    // Read in the lead's store: nothing of the template entered the repository a worker writes.
    assert_eq!(said(&repo.copy, &["cat-file", "-t", &id]), "");
}

#[test]
fn a_commit_id_works_as_the_lock_and_the_target() {
    let repo = fixture("sync-ids", &[("tools/a", "a\n")]);
    let old = said(&repo.template, &["rev-parse", "HEAD"]);
    let lock = format!("TEMPLATE_TAG={old}\n");
    write(&repo.copy.join(".claude/template.lock"), &lock);
    commit(&repo.copy);
    write(&repo.template.join("tools/a"), "b\n");
    commit(&repo.template);
    let new = said(&repo.template, &["rev-parse", "HEAD"]);
    write(&repo.template.join("tools/a"), "later\n");
    commit(&repo.template);

    ok(&repo.sync(&new));

    assert_eq!(repo.read("tools/a").as_deref(), Some("b\n"));
}

#[test]
fn an_added_file_never_overwrites_a_local_one() {
    let repo = fixture("sync-added", &[("tools/a", "a\n")]);
    write(&repo.copy.join("tools/n"), "mine\n");
    commit(&repo.copy);
    write(&repo.template.join("tools/n"), "theirs\n");
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    let merged = repo.read("tools/n").unwrap();
    assert!(merged.contains("mine\n") && merged.contains("theirs\n"));
}

#[test]
fn two_files_merge_in_one_run() {
    let repo = fixture("sync-two", &[("tools/a", LINES), ("tools/b", LINES)]);
    for path in ["tools/a", "tools/b"] {
        write(&repo.copy.join(path), &LINES.replace("one", "local"));
        write(
            &repo.template.join(path),
            &LINES.replace("five", "upstream"),
        );
    }
    commit(&repo.copy);
    repo.release();

    ok(&repo.sync("template-v2"));

    let merged = "local\ntwo\nthree\nfour\nupstream\n";
    assert_eq!(repo.read("tools/b").as_deref(), Some(merged));
}

#[test]
fn template_home_picks_what_keeps_its_path() {
    let repo = fixture("sync-home", &[("README.md", "a\n"), ("tools/a", "a\n")]);
    let template = repo.template.display();
    let env = format!("TEMPLATE_REPO={template}\nTEMPLATE_HOME=README.md\n");
    write(&repo.copy.join(".claude/project.env"), &env);
    commit(&repo.copy);
    write(&repo.template.join("README.md"), "b\n");
    write(&repo.template.join("tools/a"), "b\n");
    repo.release();

    ok(&repo.sync("template-v2"));

    assert_eq!(repo.read("README.md").as_deref(), Some("b\n"));
    assert_eq!(repo.read("tools/a").as_deref(), Some("a\n"));
    let vendored = repo.read("vendor/claude-code-config/tools/a");
    assert_eq!(vendored.as_deref(), Some("b\n"));
}

#[test]
fn a_worktree_cannot_choose_the_template_repository() {
    let repo = fixture("sync-config", &[("tools/a", "a\n")]);
    write(&repo.template.join("tools/a"), "b\n");
    repo.release();
    let tree = repo.dir.path().join("tree");
    let at = tree.to_str().unwrap();
    git(&repo.copy, &["worktree", "add", "-q", "-b", "wt", at]);
    write(
        &tree.join(".claude/project.env"),
        "TEMPLATE_REPO=/nowhere\n",
    );
    commit(&tree);

    ok(&run(repo.command("template-v2").current_dir(&tree), ""));

    let synced = std::fs::read_to_string(tree.join("tools/a")).unwrap();
    assert_eq!(synced, "b\n");
}

#[test]
fn other_spellings_of_settings_are_not_written() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let repo = fixture("sync-spelling", &[("tools/a", "a\n")]);
    write(&repo.template.join(".claude/Settings.json"), "{}\n");
    repo.release();

    ok(&repo.sync("template-v2"));

    assert!(!repo.copy.join(".claude/Settings.json").exists());
}

#[test]
fn a_path_a_disk_could_write_elsewhere_is_refused() {
    let repo = fixture("sync-unicode", &[("tools/a", "a\n")]);
    write(&repo.template.join("tools/\u{17f}"), "b\n");
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(out.stderr.contains("elsewhere"), "{}", out.stderr);
}

#[test]
fn a_linked_lock_is_not_written_through() {
    let repo = fixture("sync-lock", &[("tools/a", "a\n")]);
    repo.release();
    let outside = repo.dir.path().join("outside");
    write(&outside, "TEMPLATE_TAG=template-v1\n");
    let lock = repo.copy.join(".claude/template.lock");
    std::fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(&outside, &lock).unwrap();
    commit(&repo.copy);

    assert_eq!(repo.sync("template-v2").code, 2);

    let kept = std::fs::read_to_string(outside).unwrap();
    assert_eq!(kept, "TEMPLATE_TAG=template-v1\n");
}

#[test]
fn a_file_git_ignores_is_never_written() {
    let repo = fixture("sync-ignored", &[(".gitignore", "tools/secret\n")]);
    write(&repo.copy.join("tools/secret"), "mine\n");
    // The template tracks what its own rules ignore, so plain `add -A` would skip it.
    for name in ["tools/secret", "tools/other", ".claude/late"] {
        write(&repo.template.join(name), "theirs\n");
        git(&repo.template, &["add", "-f", name]);
    }
    let rules = "tools/secret\ntools/other\n.claude/late\n";
    write(&repo.template.join(".gitignore"), rules);
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert_eq!(repo.read("tools/secret").as_deref(), Some("mine\n"));
    assert_eq!(repo.read("tools/other"), None);
    assert_eq!(repo.read(".claude/late"), None);
    let kept = "kept .claude/late: git ignores it";
    assert!(out.stdout.contains(kept), "{}", out.stdout);
}

#[test]
fn a_checkout_that_converts_files_is_not_synced() {
    let repo = fixture("sync-convert", &[("tools/a", "a\n")]);
    write(&repo.template.join("tools/a"), "b\n");
    repo.release();
    let refused = |why: &str| {
        let out = repo.sync("template-v2");
        assert_eq!(out.code, 2, "{why}: {}{}", out.stdout, out.stderr);
        assert!(out.stderr.contains(why), "{why}: {}", out.stderr);
    };
    for key in ["core.fileMode", "core.symlinks"] {
        git(&repo.copy, &["config", key, "false"]);
        refused(key);
        git(&repo.copy, &["config", key, "true"]);
    }

    for flag in ["skip-worktree", "assume-unchanged"] {
        git(
            &repo.copy,
            &["update-index", &format!("--{flag}"), "tools/a"],
        );
        refused("git hides changes to tools/a");
        let off = format!("--no-{flag}");
        git(&repo.copy, &["update-index", &off, "tools/a"]);
    }

    // A conversion that leaves the line endings as they were.
    write(&repo.copy.join("tools/a"), "a\n$Id$\n");
    write(&repo.copy.join(".gitattributes"), "tools/a ident\n");
    commit(&repo.copy);
    std::fs::remove_file(repo.copy.join("tools/a")).unwrap();
    git(&repo.copy, &["checkout", "-q", "--", "tools/a"]);
    refused("git converts tools/a");
}

#[test]
fn a_converted_file_outside_the_template_is_tolerated() {
    let repo = fixture("sync-convert-other", &[("tools/a", "a\n")]);
    write(&repo.copy.join("src/c"), "c\n");
    write(&repo.copy.join(".gitattributes"), "src/c text eol=crlf\n");
    commit(&repo.copy);
    std::fs::remove_file(repo.copy.join("src/c")).unwrap();
    git(&repo.copy, &["checkout", "-q", "--", "src/c"]);
    write(&repo.template.join("tools/a"), "b\n");
    repo.release();

    ok(&repo.sync("template-v2"));
}

#[test]
fn a_release_cannot_remove_the_rule_that_hides_a_file_it_changes() {
    let files = [
        (".claude/.gitattributes", "note ident\n"),
        (".claude/note", "a\n"),
    ];
    let repo = fixture("sync-unrule", &files);
    git(&repo.template, &["rm", "-q", ".claude/.gitattributes"]);
    write(&repo.template.join(".claude/note"), "$Id: hidden $\n");
    repo.release();

    let out = repo.sync("template-v2");

    // The rule stays, so the write it would hide is refused, with its removal already shown.
    assert!(out.stdout.contains("-note ident"), "{}", out.stdout);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(out.stderr.contains(".claude/note"), "{}", out.stderr);
    assert_eq!(repo.read(".claude/note").as_deref(), Some("a\n"));
    let rules = repo.read(".claude/.gitattributes");
    assert_eq!(rules.as_deref(), Some("note ident\n"));
}

#[test]
fn a_gitattributes_is_printed_and_never_written() {
    let repo = fixture("sync-attributes", &[("tools/a", "a\n")]);
    // Each rule governs its own file. Through the index, so it converts nothing in the template.
    // An escape a terminal would obey, and a NUL that would make git call the file binary.
    let text = ".gitattributes ident\n# $Id: hidden $\n\x1b[2K\0\n";
    let blob = fed(&repo.template, &["hash-object", "-w", "--stdin"], text);
    for name in [
        ".claude/.gitattributes",
        "tools/.GitAttributes",
        ".gitattributes",
    ] {
        let added = format!("100644,{blob},{name}");
        git(
            &repo.template,
            &["update-index", "--add", "--cacheinfo", &added],
        );
    }
    git(&repo.template, &["commit", "-q", "-m", "c"]);
    git(&repo.template, &["tag", "template-v2"]);

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    for name in [
        ".claude/.gitattributes",
        "tools/.GitAttributes",
        "vendor/claude-code-config/.gitattributes",
    ] {
        assert_eq!(repo.read(name), None, "{name}");
    }
    assert!(out.stdout.contains("+# $Id: hidden"), "{}", out.stdout);
    assert!(!out.stdout.contains(['\x1b', '\0']), "{:?}", out.stdout);
}

#[test]
fn a_removed_gitattributes_is_printed_and_kept() {
    let files = [
        (".claude/.gitattributes", "note text\n"),
        ("tools/a", "a\n"),
    ];
    let repo = fixture("sync-attr-removed", &files);
    git(&repo.template, &["rm", "-q", ".claude/.gitattributes"]);
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let rules = repo.read(".claude/.gitattributes");
    assert_eq!(rules.as_deref(), Some("note text\n"));
    assert!(out.stdout.contains("-note text"), "{}", out.stdout);
}

#[test]
fn a_file_git_ignores_is_not_removed() {
    let repo = fixture("sync-ignored-rm", &[("tools/gone", "x\n")]);
    git(&repo.copy, &["rm", "-q", "--cached", "tools/gone"]);
    write(&repo.copy.join(".gitignore"), "tools/gone\n");
    commit(&repo.copy);
    std::fs::remove_file(repo.template.join("tools/gone")).unwrap();
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert_eq!(repo.read("tools/gone").as_deref(), Some("x\n"));
    let kept = "kept tools/gone: git ignores it";
    assert!(out.stdout.contains(kept), "{}", out.stdout);
}

#[test]
fn only_the_owner_bit_makes_a_file_executable() {
    let repo = fixture("sync-mode", &[("tools/a", "a\n")]);
    let group = std::fs::Permissions::from_mode(0o654);
    std::fs::set_permissions(repo.copy.join("tools/a"), group).unwrap();
    std::fs::remove_file(repo.template.join("tools/a")).unwrap();
    repo.release();

    ok(&repo.sync("template-v2"));

    assert_eq!(repo.read("tools/a"), None);
}

#[test]
fn a_hard_link_or_a_folder_in_the_way_is_left_alone() {
    let repo = fixture("sync-blocked", &[("tools/h", "h\n")]);
    let outside = repo.dir.path().join("outside");
    write(&outside, "h\n");
    std::fs::remove_file(repo.copy.join("tools/h")).unwrap();
    std::fs::hard_link(&outside, repo.copy.join("tools/h")).unwrap();
    write(&repo.copy.join("tools/n/mine"), "mine\n");
    commit(&repo.copy);
    write(&repo.template.join("tools/h"), "new\n");
    write(&repo.template.join("tools/n"), "new\n");
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    for said in [
        "kept tools/h: it has another hard link",
        "kept tools/n: it is a folder",
    ] {
        assert!(out.stdout.contains(said), "{}", out.stdout);
    }
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "h\n");
}

#[test]
fn a_binary_file_changed_on_both_sides_is_kept() {
    let files = [("tools/b", "a\0\n"), ("tools/z", "z\n")];
    let repo = fixture("sync-binary", &files);
    write(&repo.copy.join("tools/b"), "mine\0\n");
    commit(&repo.copy);
    write(&repo.template.join("tools/b"), "theirs\0\n");
    write(&repo.template.join("tools/z"), "z2\n");
    repo.release();

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    let kept = "kept tools/b: a binary file changed on both sides";
    assert!(out.stdout.contains(kept), "{}", out.stdout);
    assert_eq!(repo.read("tools/b").as_deref(), Some("mine\0\n"));
    assert_eq!(repo.read("tools/z").as_deref(), Some("z2\n"));
}

/// The stdout of a git call in `repo` fed `input`.
fn fed(repo: &Path, args: &[&str], input: &str) -> String {
    let mut command = common::isolated("git");
    // `commit-tree` needs an identity, which no config here gives.
    for role in ["AUTHOR", "COMMITTER"] {
        command.env(format!("GIT_{role}_NAME"), "t");
        command.env(format!("GIT_{role}_EMAIL"), "t@t");
    }
    let out = run(command.arg("-C").arg(repo).args(args), input);
    assert_eq!(out.code, 0, "{}", out.stderr);
    out.stdout.trim().to_owned()
}

#[test]
fn two_spellings_of_one_name_are_refused() {
    let repo = fixture("sync-fold", &[("tools/a", "a\n")]);
    let blob = fed(&repo.template, &["hash-object", "-w", "--stdin"], "x\n");
    // Through the index, since a case-insensitive disk holds one file for both.
    for name in ["tools/Dup", "tools/dup"] {
        let added = format!("100644,{blob},{name}");
        git(
            &repo.template,
            &["update-index", "--add", "--cacheinfo", &added],
        );
    }
    git(&repo.template, &["commit", "-q", "-m", "c"]);
    git(&repo.template, &["tag", "template-v2"]);

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(out.stderr.contains("elsewhere"), "{}", out.stderr);
}

#[test]
fn a_dot_git_part_is_never_written() {
    let repo = fixture("sync-dot-git", &[("tools/a", "a\n")]);
    let template = &repo.template;
    let blob = fed(template, &["hash-object", "-w", "--stdin"], "x\n");
    let entry = |mode: &str, kind: &str, id: &str, name: &str| {
        fed(
            template,
            &["mktree"],
            &format!("{mode} {kind} {id}\t{name}\n"),
        )
    };
    let hooks = entry("100644", "blob", &blob, "planted");
    let tools = entry("040000", "tree", &hooks, ".git");
    let root = entry("040000", "tree", &tools, "tools");
    let commit = fed(template, &["commit-tree", "-m", "c", &root], "");
    git(template, &["tag", "template-v2", &commit]);

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    // The store's fsck refuses the tree on arrival.
    assert!(out.stderr.contains("cannot fetch"), "{}", out.stderr);
    assert!(!repo.copy.join("tools/.git").exists());
}

#[test]
fn a_repository_that_cannot_be_pinned_is_not_synced() {
    let repo = fixture("sync-pin", &[("tools/a", "a\n")]);
    write(&repo.template.join("tools/a"), "b\n");
    repo.release();
    git(&repo.copy, &["config", "extensions.worktreeConfig", "true"]);

    let out = repo.sync("template-v2");

    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert_eq!(repo.read("tools/a").as_deref(), Some("a\n"));
}

/// Logs the URL, its last argument, and answers with `$T/sums`, else fails saying `$T/error`.
const CURL: &str = r#"#!/bin/sh
for url; do :; done
echo "$url" >>"$T/curl.log"
# A release asset shows only when curl follows redirects and fails on an error page.
case $1 in -*f*L*) ;; *) exit 0 ;; esac
cat "$T/sums" 2>/dev/null && exit 0
cat "$T/error" >&2
exit 22
"#;

impl Fixture {
    /// Give the copy a release URL, and put a fake curl where `sync_releases` finds it.
    fn take_releases(&self) {
        executable(&self.dir.path().join("bin/curl"), CURL);
        let env = self.copy.join(".claude/project.env");
        let mut text = std::fs::read_to_string(&env).unwrap();
        text.push_str("HOOKS_RELEASE_URL=https://releases.example/releases/latest/download\n");
        write(&env, &text);
        commit(&self.copy);
    }

    fn sync_releases(&self, tag: &str) -> Output {
        let mut command = self.command(tag);
        command
            .env("PATH", path_with(&[&self.dir.path().join("bin")]))
            .env("T", self.dir.path());
        run(command.current_dir(&self.copy), "")
    }
}

#[test]
fn the_lock_pins_the_newest_release_the_template_commit_contains() {
    let repo = fixture("sync-release", &[("tools/a", "a\n")]);
    repo.take_releases();
    // A lightweight tag, a newer annotated one, and one after the commit synced to.
    commit(&repo.template);
    git(&repo.template, &["tag", "v1.9.0"]);
    commit(&repo.template);
    git(&repo.template, &["tag", "-a", "-m", "v1.10.0", "v1.10.0"]);
    repo.release();
    commit(&repo.template);
    git(&repo.template, &["tag", "v2.0.0"]);
    let (arm, x86, not_hex) = ("a".repeat(64), "b".repeat(64), "z".repeat(64));
    write(
        &repo.dir.path().join("sums"),
        &format!(
            "{arm}  claude-hooks-darwin-arm64\n{x86} *claude-hooks-linux-x86_64\n\
             {arm}  notes.txt\nshort  claude-hooks-linux-aarch64\n\
             {arm}  claude-hooks-linux-x86_64.sig\n{not_hex}  claude-hooks-linux-riscv64\n"
        ),
    );

    ok(&repo.sync_releases("template-v2"));

    let id = said(&repo.template, &["rev-parse", "template-v2^{commit}"]);
    let lock = format!(
        "TEMPLATE_TAG=template-v2\nTEMPLATE_COMMIT={id}\nHOOKS_TAG=v1.10.0\n\
         HOOKS_SHA256_darwin-arm64={arm}\nHOOKS_SHA256_linux-x86_64={x86}\n"
    );
    assert_eq!(repo.read(".claude/template.lock"), Some(lock));
    let asked = std::fs::read_to_string(repo.dir.path().join("curl.log")).unwrap();
    assert_eq!(
        asked,
        "https://releases.example/releases/download/v1.10.0/SHA256SUMS\n"
    );
}

#[test]
fn a_release_it_cannot_check_is_not_pinned() {
    let repo = fixture("sync-unpinned", &[("tools/a", "a\n")]);
    repo.take_releases();
    git(&repo.template, &["tag", "v1.0.0"]);
    write(&repo.template.join("tools/a"), "b\n");
    repo.release();
    let error = repo.dir.path().join("error");

    write(
        &error,
        "curl: (6) Could not resolve host: releases.example\n",
    );
    let out = repo.sync_releases("template-v2");
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(out.stderr.contains("could not fetch"), "{}", out.stderr);
    assert_eq!(said(&repo.copy, &["status", "--porcelain"]), "");

    let unpinned = |why: &str| {
        let out = repo.sync_releases("template-v2");
        ok(&out);
        assert!(out.stderr.contains(why), "{why}: {}", out.stderr);
        let lock = repo.read(".claude/template.lock").unwrap();
        assert!(!lock.contains("HOOKS_"), "{why}: {lock}");
        commit(&repo.copy);
    };
    write(&error, "curl: (22) The requested URL returned error: 404\n");
    unpinned("release v1.0.0 has no SHA256SUMS");
    write(&repo.dir.path().join("sums"), "nothing here\n");
    unpinned("lists no claude-hooks binary");
    git(&repo.template, &["tag", "-d", "v1.0.0"]);
    // A floating major tag is no release.
    git(&repo.template, &["tag", "v1"]);
    unpinned("no vX.Y.Z tag");

    let env = repo.copy.join(".claude/project.env");
    let text = std::fs::read_to_string(&env).unwrap();
    write(&env, &text.replace("/latest/download", "/download/v1.0.0"));
    commit(&repo.copy);
    unpinned("does not end in /latest/download");
}

#[test]
fn a_template_whose_tags_cannot_be_listed_stops_before_writing() {
    let repo = fixture("sync-unlisted-tags", &[("tools/a", "a\n")]);
    repo.take_releases();
    write(&repo.template.join("tools/a"), "b\n");
    repo.release();
    let git_but_for_the_list = format!(
        "#!/bin/sh\ncase \"$*\" in *'refs/tags/v*'*) exit 128 ;; esac\nexec '{}' \"$@\"\n",
        common::find_git().display()
    );
    executable(&repo.dir.path().join("bin/git"), &git_but_for_the_list);

    let out = repo.sync_releases("template-v2");

    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stderr.contains("cannot list the tags"),
        "{}",
        out.stderr
    );
    assert_eq!(said(&repo.copy, &["status", "--porcelain"]), "");
}
