mod common;

use common::{executable, git, git_command, git_stdout, hook, run, write, Output, TempDir};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const REVIEW: &str = "plugins/review/skills/pr-ci-review/REVIEW.md";
const LINK: &str = "plugins/core/skills/pr-ci-review/REVIEW.md";

/// A main checkout on `feature`, one branch off the trunk its origin holds.
struct Repo {
    tmp: TempDir,
}

impl Repo {
    fn new(test: &str) -> Repo {
        let tmp = TempDir::new(&format!("export-{test}"));
        git(
            tmp.path(),
            &["init", "-q", "--bare", "-b", "main", "origin"],
        );
        git(tmp.path(), &["init", "-q", "-b", "main", "main"]);
        let repo = Repo { tmp };
        let main = repo.main();
        write(&main.join(REVIEW), "review\n");
        write(&main.join("plugins/core/agents/a.md"), "agent\n");
        let script = main.join("plugins/core/skills/s/run.sh");
        write(&script, "#!/bin/sh\n");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("mark the script executable");
        let link = main.join(LINK);
        std::fs::create_dir_all(link.parent().expect("a parent")).expect("create parents");
        symlink(format!("../../../../{REVIEW}"), link).expect("link the review file");
        write(&main.join("outside.txt"), "not exported\n");
        repo.commit("base");
        git(&main, &["remote", "add", "origin", "../origin"]);
        git(&main, &["push", "-q", "origin", "main"]);
        git(&main, &["checkout", "-q", "-b", "feature"]);
        repo
    }

    fn main(&self) -> PathBuf {
        self.tmp.path().join("main")
    }

    fn out(&self) -> PathBuf {
        self.tmp.path().join("export")
    }

    /// Commit every file of the checkout and return the commit's id.
    fn commit(&self, message: &str) -> String {
        git(&self.main(), &["add", "-A"]);
        git(&self.main(), &["commit", "-q", "-m", message]);
        git_stdout(&self.main(), &["rev-parse", "HEAD"])
    }

    fn export_from(&self, cwd: &Path, sha: &str, dir: &Path) -> Output {
        let mut command = hook("plugin-export");
        command.arg(sha).arg(dir).current_dir(cwd).env("PWD", cwd);
        run(&mut command, "")
    }

    fn export(&self, sha: &str) -> Output {
        self.export_from(&self.main(), sha, &self.out())
    }

    /// Commit the index plus a file at `path`, which a disk that folds case could not hold beside
    /// the others.
    fn commit_entry(&self, path: &str) -> String {
        let main = self.main();
        let blob = git_stdout(&main, &["rev-parse", "HEAD:plugins/core/agents/a.md"]);
        let entry = format!("100644,{blob},{path}");
        git(&main, &["update-index", "--add", "--cacheinfo", &entry]);
        let tree = git_stdout(&main, &["write-tree"]);
        git_stdout(&main, &["commit-tree", &tree, "-p", "HEAD", "-m", path])
    }

    fn blob(&self, text: &str) -> String {
        let file = self.tmp.path().join("blob");
        write(&file, text);
        let path = file.to_str().expect("a UTF-8 path");
        git_stdout(&self.main(), &["hash-object", "-w", path])
    }

    /// Write a tree that git's own commands would not build, each entry its mode, name and id.
    fn tree(&self, entries: &[(&str, &str, &str)]) -> String {
        let mut raw = Vec::new();
        for (mode, name, id) in entries {
            raw.extend(format!("{mode} {name}\0").bytes());
            raw.extend((0..id.len()).step_by(2).map(|at| {
                u8::from_str_radix(&id[at..at + 2], 16).expect("a hexadecimal object id")
            }));
        }
        let file = self.tmp.path().join("tree");
        std::fs::write(&file, raw).expect("write the tree");
        let path = file.to_str().expect("a UTF-8 path");
        let args = ["hash-object", "-t", "tree", "--literally", "-w", path];
        git_stdout(&self.main(), &args)
    }

    /// A commit on HEAD whose only folder is `plugins/core`, holding `entries`.
    fn commit_core(&self, entries: &[(&str, &str, &str)]) -> String {
        let core = self.tree(entries);
        let plugins = self.tree(&[("40000", "core", &core)]);
        let root = self.tree(&[("40000", "plugins", &plugins)]);
        let args = ["commit-tree", &root, "-p", "HEAD", "-m", "crafted"];
        git_stdout(&self.main(), &args)
    }

    /// An export of `sha` that finds `script` as its tar.
    fn export_with_tar(&self, sha: &str, script: &str) -> Command {
        let bin = self.tmp.path().join("bin");
        executable(&bin.join("tar"), script);
        let path = std::env::var("PATH").expect("a PATH");
        let mut command = hook("plugin-export");
        command
            .arg(sha)
            .arg(self.out())
            .current_dir(self.main())
            .env("PWD", self.main())
            .env("PATH", format!("{}:{path}", bin.display()));
        command
    }

    /// What plain `git archive` writes for the exported paths of `sha`.
    fn archived(&self, sha: &str) -> BTreeMap<String, String> {
        let tar = self.tmp.path().join("plain.tar");
        let dir = self.tmp.path().join("plain");
        let output = format!("--output={}", tar.display());
        git(
            &self.main(),
            &["archive", &output, sha, "plugins/core", REVIEW],
        );
        std::fs::create_dir_all(&dir).expect("create the folder");
        let status = std::process::Command::new("tar")
            .arg("-xf")
            .arg(&tar)
            .arg("-C")
            .arg(&dir)
            .status()
            .expect("run tar");
        assert!(status.success(), "tar failed");
        files(&dir)
    }
}

/// Each file and link under `root`, as its kind, whether it can run, and its content.
fn files(root: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("list the folder") {
            let path = entry.expect("read an entry").path();
            let kind = path.symlink_metadata().expect("stat the entry");
            let name = path.strip_prefix(root).expect("under the root");
            let text = if kind.is_dir() {
                folders.push(path.clone());
                continue;
            } else if kind.is_symlink() {
                let target = std::fs::read_link(&path).expect("read the link");
                format!("link {}", target.display())
            } else {
                let runs = kind.permissions().mode() & 0o111 != 0;
                let bytes = std::fs::read(&path).expect("read the file");
                format!("file {runs} {}", String::from_utf8_lossy(&bytes))
            };
            found.insert(name.display().to_string(), text);
        }
    }
    found
}

fn refused(out: &Output, reason: &str) {
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr.contains(reason),
        "want {reason:?}: {}",
        out.stderr
    );
}

#[test]
fn a_clean_branch_exports_what_git_archive_writes() {
    let repo = Repo::new("clean");
    write(&repo.main().join("plugins/core/agents/a.md"), "edited\n");
    let sha = repo.commit("edit");
    let base = git_stdout(&repo.main(), &["rev-parse", "main"]);

    let out = repo.export(&sha);

    assert_eq!(out.code, 0, "{}", out.text());
    let exported = files(&repo.out());
    assert_eq!(exported, repo.archived(&sha));
    assert_eq!(exported["plugins/core/agents/a.md"], "file false edited\n");
    assert_eq!(
        exported["plugins/core/skills/s/run.sh"],
        "file true #!/bin/sh\n"
    );
    assert_eq!(exported[LINK], format!("link ../../../../{REVIEW}"));
    assert_eq!(exported.len(), 4, "{exported:?}");
    let since = format!("since origin's main, {base}:");
    assert!(out.stdout.contains(&since), "{}", out.stdout);
    assert!(out.stdout.contains("-agent\n+edited\n"), "{}", out.stdout);
}

#[test]
fn a_branch_that_substitutes_commit_text_is_refused() {
    let repo = Repo::new("subst");
    let main = repo.main();
    write(
        &main.join("plugins/core/.gitattributes"),
        "* export-subst\n",
    );
    write(&main.join("plugins/core/agents/a.md"), "$Format:%B$\n");
    let sha = repo.commit("injected text");
    assert_eq!(
        repo.archived(&sha)["plugins/core/agents/a.md"],
        "file false injected text\n\n",
        "the fixture must be one git archive rewrites"
    );

    refused(&repo.export(&sha), "plugins/core/.gitattributes");

    assert!(!repo.out().exists(), "the export folder was made");
}

#[test]
fn a_branch_that_names_a_filter_driver_is_refused_before_it_runs() {
    let repo = Repo::new("filter");
    let main = repo.main();
    let marker = repo.tmp.path().join("ran");
    let smudge = format!("touch '{}'; cat", marker.display());
    git(&main, &["config", "filter.evil.smudge", &smudge]);
    write(&main.join(".gitattributes"), "* filter=evil\n");
    let sha = repo.commit("filter");
    repo.archived(&sha);
    assert!(marker.exists(), "the fixture's driver must run on archive");
    std::fs::remove_file(&marker).expect("remove the marker");
    std::fs::create_dir(repo.out()).expect("make the export folder");

    refused(&repo.export(&sha), ".gitattributes");

    assert!(!marker.exists(), "the driver ran");
    assert!(files(&repo.out()).is_empty(), "the export wrote files");
}

#[test]
fn an_attributes_file_anywhere_in_the_tree_is_refused() {
    let repo = Repo::new("anywhere");
    for path in [
        ".claude/.gitattributes",
        "docs/deep/.gitattributes",
        "plugins/core/skills/.GitAttributes",
    ] {
        git(&repo.main(), &["checkout", "-q", "-B", "feature", "main"]);
        write(&repo.main().join(path), "*.md text\n");
        let sha = repo.commit(path);

        refused(&repo.export(&sha), path);
        assert!(!repo.out().exists(), "{path}: the export folder was made");
    }
}

#[test]
fn a_branch_behind_a_trunk_that_added_attributes_is_refused() {
    let repo = Repo::new("behind");
    let main = repo.main();
    let sha = git_stdout(&main, &["rev-parse", "HEAD"]);
    git(&main, &["checkout", "-q", "main"]);
    write(&main.join(".gitattributes"), "*.md text\n");
    repo.commit("attributes");
    git(&main, &["push", "-q", "origin", "main"]);

    refused(&repo.export(&sha), "merge the trunk");
}

#[test]
fn the_trunk_comes_from_origin_not_from_a_local_ref() {
    let repo = Repo::new("local-ref");
    write(&repo.main().join(".gitattributes"), "* export-subst\n");
    let sha = repo.commit("attributes");
    git(&repo.main(), &["update-ref", "refs/heads/main", &sha]);
    git(
        &repo.main(),
        &["update-ref", "refs/remotes/origin/main", &sha],
    );

    refused(&repo.export(&sha), ".gitattributes");
}

#[test]
fn a_replace_ref_does_not_change_the_export() {
    let repo = Repo::new("replace");
    let sha = git_stdout(&repo.main(), &["rev-parse", "HEAD"]);
    write(&repo.main().join("plugins/core/agents/a.md"), "swapped\n");
    let other = repo.commit("other");
    git(&repo.main(), &["replace", &sha, &other]);

    let out = repo.export(&sha);

    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        files(&repo.out())["plugins/core/agents/a.md"],
        "file false agent\n"
    );
    assert!(!out.stdout.contains("+swapped"), "{}", out.stdout);
}

#[test]
fn a_run_from_a_subfolder_exports_the_whole_plugin_and_shows_its_diff() {
    let repo = Repo::new("subfolder");
    write(&repo.main().join("plugins/core/agents/a.md"), "edited\n");
    let sha = repo.commit("edit");

    let out = repo.export_from(&repo.main().join("plugins"), &sha, &repo.out());

    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(files(&repo.out()), repo.archived(&sha));
    assert!(out.stdout.contains("-agent\n+edited\n"), "{}", out.stdout);
}

#[test]
fn the_plugin_folder_to_load_is_quoted_for_a_shell() {
    let repo = Repo::new("quoted");
    let sha = git_stdout(&repo.main(), &["rev-parse", "HEAD"]);
    let root = repo.tmp.path().canonicalize().expect("resolve the folder");

    let out = repo.export_from(&repo.main(), &sha, &root.join("it's here"));

    assert_eq!(out.code, 0, "{}", out.text());
    let line = format!(
        r"claude --plugin-dir '{}/it'\''s here/plugins/core'",
        root.display()
    );
    assert!(out.stdout.contains(&line), "{}", out.stdout);
}

/// Commit a link at `plugins/core/agents/b.md` to `target`, and check the export refuses it.
fn refuses_a_link(test: &str, target: &str) {
    let repo = Repo::new(test);
    symlink(target, repo.main().join("plugins/core/agents/b.md")).expect("add the link");
    let sha = repo.commit("link");

    refuses_the_export(&repo, &sha, "the link plugins/core/agents/b.md");
}

#[test]
fn an_absolute_link_is_refused() {
    refuses_a_link("absolute", "/etc/hosts");
}

#[test]
fn a_link_that_climbs_out_of_the_export_is_refused() {
    // One step above the root, then the path of a file the export holds.
    refuses_a_link("climbs", "../../../../plugins/core/agents/a.md");
}

#[test]
fn a_link_to_a_file_the_export_does_not_hold_is_refused() {
    refuses_a_link("unheld", "../../../outside.txt");
}

#[test]
fn a_link_to_a_link_is_refused() {
    refuses_a_link("chain", "../skills/pr-ci-review/REVIEW.md");
}

#[test]
fn a_link_with_a_dot_dot_after_a_name_is_refused() {
    refuses_a_link("midpath", "../skills/../agents/a.md");
}

#[test]
fn a_link_to_a_folder_is_refused() {
    refuses_a_link("to-folder", "../skills");
}

#[test]
fn a_link_to_an_executable_or_a_sibling_file_is_exported() {
    let repo = Repo::new("accepted-links");
    let agents = repo.main().join("plugins/core/agents");
    symlink("../skills/s/run.sh", agents.join("b.md")).expect("link the script");
    symlink("a.md", agents.join("c.md")).expect("link the sibling");
    let sha = repo.commit("links");

    let out = repo.export(&sha);

    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(files(&repo.out()), repo.archived(&sha));
}

#[test]
fn a_link_whose_blob_is_missing_is_refused() {
    let repo = Repo::new("no-blob");
    let sha = repo.commit_core(&[("120000", "x", &"1".repeat(40))]);

    refuses_the_export(&repo, &sha, "cannot read the tree");
}

#[test]
fn a_control_byte_in_a_name_is_refused() {
    for (test, byte, escape) in [("escape", "\u{1b}", "u001b"), ("delete", "\u{7f}", "u007f")] {
        let repo = Repo::new(test);
        let sha = repo.commit_entry(&format!("plugins/core/agents/a{byte}b"));

        let reason = [
            "could write plugins/core/agents/a",
            "\\",
            escape,
            "b elsewhere",
        ]
        .concat();
        refuses_the_export(&repo, &sha, &reason);
    }
}

#[test]
fn a_name_with_an_empty_part_is_refused() {
    let repo = Repo::new("empty-part");
    let file = repo.blob("file\n");
    let folder = repo.tree(&[("100644", "a", &file)]);
    // The folder is listed, so only the empty part after its slash refuses the file.
    let sha = repo.commit_core(&[("40000", "y", &folder), ("100644", "y/", &file)]);

    refuses_the_export(&repo, &sha, "could write plugins/core/y/ elsewhere");
}

fn refuses_the_export(repo: &Repo, sha: &str, reason: &str) {
    refused(&repo.export(sha), reason);
    assert!(!repo.out().exists(), "the export folder was made");
}

#[test]
fn two_files_that_differ_only_in_case_are_refused() {
    let repo = Repo::new("case");
    let sha = repo.commit_entry("plugins/core/agents/A.md");

    let reason = "plugins/core/agents/A.md and plugins/core/agents/a.md can be one name on disk";
    refuses_the_export(&repo, &sha, reason);
}

#[test]
fn a_file_named_as_a_folder_in_another_case_is_refused() {
    let repo = Repo::new("case-folder");
    let sha = repo.commit_entry("plugins/core/Agents");

    let reason = "plugins/core/Agents and plugins/core/agents can be one name on disk";
    refuses_the_export(&repo, &sha, reason);
}

#[test]
fn a_name_outside_ascii_is_refused() {
    let repo = Repo::new("non-ascii");
    // A disk that folds case takes U+017F for an s.
    let sha = repo.commit_entry("plugins/core/agents/\u{17f}.md");

    let reason = concat!(
        "could write plugins/core/agents/",
        "\\",
        "u017f.md elsewhere"
    );
    refuses_the_export(&repo, &sha, reason);
}

#[test]
fn a_name_a_disk_could_alias_is_refused() {
    for (test, name) in [
        ("dot-end", "x."),
        ("space-end", "x "),
        ("colon", "a:b.md"),
        ("star", "a*b.md"),
        ("question", "a?b.md"),
        ("quote", "a\"b.md"),
        ("less", "a<b.md"),
        ("more", "a>b.md"),
        ("pipe", "a|b.md"),
    ] {
        let repo = Repo::new(test);
        let sha = repo.commit_entry(&format!("plugins/core/agents/{name}"));

        let reason = format!("could write plugins/core/agents/{name} elsewhere");
        refuses_the_export(&repo, &sha, &reason);
    }
}

#[test]
fn a_backslash_in_a_name_is_refused() {
    let repo = Repo::new("backslash");
    let sha = repo.commit_entry("plugins/core/agents/a\\b.md");

    // The refusal shows each backslash doubled.
    refuses_the_export(
        &repo,
        &sha,
        "could write plugins/core/agents/a\\\\b.md elsewhere",
    );
}

#[test]
fn a_grafts_file_does_not_change_the_export() {
    let repo = Repo::new("grafts");
    write(&repo.main().join("plugins/core/agents/a.md"), "swapped\n");
    let other = repo.commit("other");
    // A graft that cuts the commit off from its parent hides the diff's base from a history read.
    write(&repo.main().join(".git/info/grafts"), &format!("{other}\n"));

    let out = repo.export(&other);

    assert_eq!(out.code, 0, "{}", out.text());
    // A graft would hide the diff's base; the export still shows the change.
    assert!(out.stdout.contains("+swapped"), "{}", out.stdout);
}

#[test]
fn a_folder_named_dot_is_refused() {
    let repo = Repo::new("dot");
    let file = repo.blob("file\n");
    // Counted as a folder, the dot makes this target name the file above.
    let target = repo.blob("../../../plugins/core/y");
    let dot = repo.tree(&[("120000", "x", &target)]);
    let sha = repo.commit_core(&[("40000", ".", &dot), ("100644", "y", &file)]);

    refuses_the_export(&repo, &sha, "could write plugins/core/. elsewhere");
}

#[test]
fn a_folder_named_dot_dot_is_refused() {
    let repo = Repo::new("dot-dot");
    let file = repo.blob("file\n");
    let up = repo.tree(&[("100644", "x", &file)]);
    let sha = repo.commit_core(&[("40000", "..", &up)]);

    refuses_the_export(&repo, &sha, "could write plugins/core/.. elsewhere");
}

#[test]
fn two_folders_of_one_name_are_refused() {
    let repo = Repo::new("twice");
    let file = repo.blob("file\n");
    let first = repo.tree(&[("100644", "a", &file)]);
    let second = repo.tree(&[("100644", "b", &file)]);
    let sha = repo.commit_core(&[("40000", "agents", &first), ("40000", "agents", &second)]);

    let reason = "plugins/core/agents and plugins/core/agents can be one name on disk";
    refuses_the_export(&repo, &sha, reason);
}

#[test]
fn a_name_that_makes_a_folder_the_tree_does_not_list_is_refused() {
    let repo = Repo::new("slash");
    let file = repo.blob("file\n");
    let agents = repo.tree(&[("100644", "a", &file)]);
    let sha = repo.commit_core(&[
        ("100644", "Agents/b.md", &file),
        ("40000", "agents", &agents),
    ]);

    let reason = "could write plugins/core/Agents/b.md elsewhere";
    refuses_the_export(&repo, &sha, reason);
}

#[test]
fn the_diff_escapes_what_a_terminal_would_hide_or_reorder() {
    let repo = Repo::new("escaped");
    let text = "\u{1b}[8mhidden\u{202e}\ttab\r\n";
    write(&repo.main().join("plugins/core/agents/a.md"), text);
    let sha = repo.commit("hidden");

    let out = repo.export(&sha);

    assert_eq!(out.code, 0, "{}", out.text());
    let shown = concat!(r"+\u001b[8mhidden", "\\", "u202e", r"\u0009tab\u000d");
    assert!(out.stdout.contains(shown), "{}", out.stdout);
    assert!(
        !out.stdout.contains(['\u{1b}', '\u{202e}', '\t', '\r']),
        "{:?}",
        out.stdout
    );
}

#[test]
fn the_diff_shows_the_text_whatever_attributes_and_config_say() {
    for (test, attributes, config) in [
        ("binary", "* -diff\n", None),
        (
            "textconv",
            "* diff=hide\n",
            Some(("diff.hide.textconv", "true")),
        ),
        ("external", "", Some(("diff.external", "true"))),
        ("color", "", Some(("color.ui", "always"))),
    ] {
        let repo = Repo::new(test);
        let main = repo.main();
        write(&main.join("plugins/core/agents/a.md"), "edited\n");
        let sha = repo.commit("edit");
        // Untracked, so the two trees the refusal compares do not hold it.
        write(&main.join("plugins/core/.gitattributes"), attributes);
        if let Some((key, value)) = config {
            git(&main, &["config", key, value]);
        }

        let out = repo.export(&sha);

        assert_eq!(out.code, 0, "{test}: {}", out.text());
        assert!(
            out.stdout.contains("\n-agent\n+edited\n"),
            "{test}: {}",
            out.stdout
        );
    }
}

/// U+202E as the command prints it, spelled so that no editor turns it into the character.
const BIDI: &str = concat!("\\", "u202e");

#[test]
fn the_diff_tells_a_character_from_text_that_spells_its_escape() {
    let repo = Repo::new("spelled");
    let text = concat!("a\u{202e}b ", "\\", "u202e\n");
    write(&repo.main().join("plugins/core/agents/a.md"), text);
    let sha = repo.commit("spelled");

    let out = repo.export(&sha);

    assert_eq!(out.code, 0, "{}", out.text());
    let shown = ["+a", BIDI, "b \\", BIDI, "\n"].concat();
    assert!(out.stdout.contains(&shown), "{}", out.stdout);
}

#[test]
fn the_diff_shows_each_byte_that_is_not_utf_8() {
    let repo = Repo::new("bytes");
    let file = repo.main().join("plugins/core/agents/a.md");
    std::fs::write(file, b"a\xff\xe2\x80b\n").expect("write the file");
    let sha = repo.commit("bytes");

    let out = repo.export(&sha);

    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        out.stdout.contains("+a\\xff\\xe2\\x80b\n"),
        "{}",
        out.stdout
    );
}

#[test]
fn the_stderr_of_the_diff_is_escaped() {
    let repo = Repo::new("diff-stderr");
    write(&repo.main().join("plugins/core/agents/a.md"), "edited\n");
    let sha = repo.commit("edit");
    // git names a bad attribute on stderr as its bytes are.
    let attributes = repo.main().join("plugins/core/.gitattributes");
    write(&attributes, "* \u{1b}[8m\n");

    let out = repo.export(&sha);

    assert_eq!(out.code, 0, "{}", out.text());
    let shown = concat!("\\", "u001b[8m is not a valid attribute name");
    assert!(out.stderr.contains(shown), "{}", out.stderr);
    assert!(!out.stderr.contains('\u{1b}'), "{:?}", out.stderr);
}

#[test]
fn the_stderr_of_every_git_call_is_escaped() {
    let repo = Repo::new("remote-stderr");
    let main = repo.main();
    let sha = git_stdout(&main, &["rev-parse", "HEAD"]);
    git(&main, &["remote", "set-url", "origin", "../gone\u{202e}"]);

    let out = repo.export(&sha);

    refused(&out, "ls-remote origin main failed");
    assert!(out.stderr.contains(BIDI), "{}", out.stderr);
    assert!(!out.stderr.contains('\u{202e}'), "{:?}", out.stderr);
}

#[test]
fn the_stderr_of_tar_is_escaped() {
    let repo = Repo::new("tar-stderr");
    let sha = git_stdout(&repo.main(), &["rev-parse", "HEAD"]);
    let mut command = repo.export_with_tar(&sha, "#!/bin/sh\nprintf '\\033[8m\\n' >&2\nexit 1\n");

    let out = run(&mut command, "");

    refused(&out, "tar failed");
    let shown = concat!("\\", "u001b[8m");
    assert!(out.stderr.contains(shown), "{}", out.stderr);
    assert!(!out.stderr.contains('\u{1b}'), "{:?}", out.stderr);
}

#[test]
fn tar_may_fill_its_stderr_before_it_reads_the_archive() {
    let repo = Repo::new("tar-flood");
    // Each side writes more than a pipe holds: the archive in, tar's messages out.
    let big = repo.main().join("plugins/core/agents/big.md");
    write(&big, &"x".repeat(300_000));
    let sha = repo.commit("big");
    let script = "#!/bin/sh\nhead -c 200000 /dev/zero | tr '\\0' e >&2\ncat >/dev/null\n";
    let mut export = repo
        .export_with_tar(&sha, script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the export");

    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = export.try_wait().expect("check on the export") {
            break status;
        }
        if Instant::now() > deadline {
            let _ = export.kill();
            let _ = export.wait();
            panic!("the export hung on a tar that filled its stderr");
        }
        std::thread::sleep(Duration::from_millis(100));
    };

    assert!(status.success(), "{status}");
}

#[test]
fn a_refusal_escapes_the_names_the_branch_chose() {
    let repo = Repo::new("escaped-refusal");
    let main = repo.main();
    write(&main.join("\u{1b}[8m\\/.gitattributes"), "*.md text\n");
    let attributes = repo.commit("attributes");
    git(&main, &["checkout", "-q", "-B", "feature", "main"]);
    symlink("\u{1b}[2K\u{202e}\\", main.join("plugins/core/k")).expect("add the link");
    let link = repo.commit("link");

    for (sha, shown) in [
        (attributes, r"\u001b[8m\\/.gitattributes"),
        (
            link,
            concat!(
                r"the link plugins/core/k points at \u001b[2K",
                "\\",
                "u202e",
                r"\\,"
            ),
        ),
    ] {
        let out = repo.export(&sha);
        refused(&out, shown);
        assert!(
            !out.stderr.contains(['\u{1b}', '\u{202e}']),
            "{:?}",
            out.stderr
        );
    }
}

#[test]
fn the_tar_settings_of_the_shell_do_not_change_the_export() {
    let repo = Repo::new("tar-env");
    let sha = git_stdout(&repo.main(), &["rev-parse", "HEAD"]);
    let mut command = hook("plugin-export");
    command
        .arg(&sha)
        .arg(repo.out())
        .current_dir(repo.main())
        .env("PWD", repo.main())
        .env("TAPE", repo.tmp.path().join("no-such.tar"))
        .env("TAR_OPTIONS", "--exclude=a.md");

    let out = run(&mut command, "");

    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(files(&repo.out()), repo.archived(&sha));
}

#[test]
fn an_origin_whose_only_match_is_a_suffix_of_the_trunk_is_refused() {
    let repo = Repo::new("suffix");
    let sha = git_stdout(&repo.main(), &["rev-parse", "HEAD"]);
    let origin = repo.tmp.path().join("origin");
    git(&origin, &["update-ref", "refs/heads/refs/heads/main", &sha]);
    git(&origin, &["update-ref", "-d", "refs/heads/main"]);

    refused(&repo.export(&sha), "origin has no branch main");
    assert!(!repo.out().exists(), "the export folder was made");
}

#[test]
fn only_the_full_id_of_a_commit_is_exported() {
    let repo = Repo::new("id");
    let main = repo.main();
    let sha = git_stdout(&main, &["rev-parse", "HEAD"]);
    git(&main, &["tag", "-a", "-m", "tag", "v1"]);
    let tag = git_stdout(&main, &["rev-parse", "v1"]);
    let tree = git_stdout(&main, &["rev-parse", "HEAD^{tree}"]);
    for given in ["feature", "HEAD", &sha[..12], &tag, &tree] {
        refused(&repo.export(given), "is not the full id of a commit");
    }
    assert!(!repo.out().exists(), "the export folder was made");
}

#[test]
fn a_trunk_commit_missing_here_names_the_fetch_to_run() {
    let repo = Repo::new("missing");
    let sha = git_stdout(&repo.main(), &["rev-parse", "HEAD"]);
    git(repo.tmp.path(), &["clone", "-q", "origin", "other"]);
    let other = repo.tmp.path().join("other");
    write(&other.join("new.txt"), "new\n");
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "ahead"]);
    git(&other, &["push", "-q", "origin", "main"]);

    refused(&repo.export(&sha), "git fetch origin refs/heads/main");
}

#[test]
fn a_folder_that_holds_files_or_sits_in_the_checkout_is_refused() {
    let repo = Repo::new("folder");
    let main = repo.main();
    let sha = git_stdout(&main, &["rev-parse", "HEAD"]);
    let full = repo.tmp.path().join("full");
    write(&full.join("kept"), "kept\n");
    let into = repo.tmp.path().join("into");
    symlink(&main, &into).expect("link to the checkout");
    for (dir, reason) in [
        (full.clone(), "is not an empty folder"),
        (full.join("kept"), "is not an empty folder"),
        (main.join("export"), "is inside the checkout"),
        (into.join("export"), "is inside the checkout"),
    ] {
        refused(&repo.export_from(&main, &sha, &dir), reason);
    }
    assert_eq!(files(&full).len(), 1);
    assert!(!main.join("export").exists());
}

#[test]
fn an_empty_folder_takes_the_export_unless_it_links_into_the_checkout() {
    let repo = Repo::new("empty-folder");
    let main = repo.main();
    let sha = git_stdout(&main, &["rev-parse", "HEAD"]);
    let inside = main.join("empty");
    std::fs::create_dir(&inside).expect("make a folder in the checkout");
    let into = repo.tmp.path().join("into-empty");
    symlink(&inside, &into).expect("link to the folder");
    std::fs::create_dir(repo.out()).expect("make the export folder");

    refused(
        &repo.export_from(&main, &sha, &into),
        "is inside the checkout",
    );
    assert!(files(&inside).is_empty(), "the export wrote files");
    let out = repo.export(&sha);

    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(files(&repo.out()), repo.archived(&sha));
}

#[test]
fn a_relative_folder_is_taken_from_where_the_command_runs() {
    let repo = Repo::new("relative");
    let main = repo.main();
    let sha = git_stdout(&main, &["rev-parse", "HEAD"]);

    let inside = repo.export_from(&main, &sha, Path::new("trial"));
    refused(&inside, "is inside the checkout");
    let out = repo.export_from(&main, &sha, Path::new("../export"));

    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!main.join("trial").exists());
    assert_eq!(files(&repo.out()), repo.archived(&sha));
}

#[test]
fn a_folder_that_cannot_be_made_is_refused() {
    let repo = Repo::new("unmade");
    let sha = git_stdout(&repo.main(), &["rev-parse", "HEAD"]);
    let absent = repo.tmp.path().join("absent");
    for (dir, reason) in [
        (absent.join("export"), "absent/export: No such file"),
        (absent.join(".."), "names no new folder"),
    ] {
        refused(&repo.export_from(&repo.main(), &sha, &dir), reason);
    }
    assert!(!absent.exists(), "the parent was made");
}

#[test]
fn a_call_without_both_arguments_prints_the_usage() {
    refused(&run(&mut hook("plugin-export"), ""), "usage:");
}

#[test]
fn the_configured_trunk_is_compared_and_an_empty_one_means_main() {
    let repo = Repo::new("trunk");
    let main = repo.main();
    let first = git_stdout(&main, &["rev-parse", "HEAD"]);
    write(&main.join("plugins/core/agents/a.md"), "on develop\n");
    let develop = repo.commit("develop");
    git(&main, &["push", "-q", "origin", "feature:develop"]);
    for (value, trunk, base) in [("develop", "develop", &develop), ("", "main", &first)] {
        let setting = format!("GIT_TRUNK=\"{value}\"\n");
        write(&main.join(".claude/project.env"), &setting);

        let out = repo.export_from(
            &main,
            &develop,
            &repo.tmp.path().join(format!("out-{trunk}")),
        );

        assert_eq!(out.code, 0, "{trunk}: {}", out.text());
        let since = format!("since origin's {trunk}, {base}:");
        assert!(out.stdout.contains(&since), "{trunk}: {}", out.stdout);
    }
}

#[test]
fn a_trunk_that_holds_attributes_the_branch_leaves_alone_exports() {
    let repo = Repo::new("held-attributes");
    let main = repo.main();
    git(&main, &["checkout", "-q", "main"]);
    write(&main.join(".gitattributes"), "*.md text\n");
    repo.commit("attributes");
    git(&main, &["push", "-q", "origin", "main"]);
    git(&main, &["checkout", "-q", "-B", "feature", "main"]);
    write(&main.join("plugins/core/agents/a.md"), "edited\n");
    let sha = repo.commit("edit");

    let out = repo.export(&sha);

    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.contains("-agent\n+edited\n"), "{}", out.stdout);
}

#[test]
fn a_diff_that_cannot_be_shown_says_not_to_load_the_export() {
    let repo = Repo::new("unshown");
    // More than a pipe holds, so the diff is still being written when its reader quits.
    let big = repo.main().join("plugins/core/agents/big.md");
    write(&big, &"line\n".repeat(100_000));
    let sha = repo.commit("big");
    let mut export = hook("plugin-export")
        .arg(&sha)
        .arg(repo.out())
        .current_dir(repo.main())
        .env("PWD", repo.main())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the export");
    let mut stdout = BufReader::new(export.stdout.take().expect("a piped stdout"));
    // The two lines printed ahead of the diff.
    for _ in 0..2 {
        stdout.read_line(&mut String::new()).expect("read a line");
    }
    drop(stdout);

    let out = export.wait_with_output().expect("wait for the export");

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("cannot show the diff: do not load"),
        "{stderr}"
    );
}

#[test]
fn a_run_from_a_worktree_is_refused() {
    let repo = Repo::new("worktree");
    let main = repo.main();
    let sha = git_stdout(&main, &["rev-parse", "HEAD"]);
    git(
        &main,
        &["worktree", "add", "-q", "--detach", ".worktrees/issue-1"],
    );

    let out = repo.export_from(&main.join(".worktrees/issue-1"), &sha, &repo.out());

    refused(&out, "a worker writes this worktree");
    assert!(!repo.out().exists(), "the export folder was made");
}

#[test]
fn a_planted_commondir_is_refused() {
    let repo = Repo::new("commondir");
    let sha = git_stdout(&repo.main(), &["rev-parse", "HEAD"]);
    write(&repo.main().join(".git/commondir"), "../elsewhere\n");

    refused(&repo.export(&sha), "commondir");
    assert!(!repo.out().exists(), "the export folder was made");
}

#[test]
fn a_commit_without_the_plugin_writes_nothing() {
    let repo = Repo::new("no-plugin");
    let status = run(git_command(&repo.main()).args(["rm", "-rq", "plugins"]), "");
    assert_eq!(status.code, 0, "{}", status.stderr);
    let sha = repo.commit("no plugin");

    refused(&repo.export(&sha), "git archive");
    assert!(!repo.out().exists(), "the export folder was made");
}
