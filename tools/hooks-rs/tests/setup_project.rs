//! `claude-hooks init` in a repository that holds none of this project's files.
mod common;

use common::{isolated, Output, TempDir};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;

const CREATED: [&str; 6] = [
    ".claude/project.env",
    "AGENTS.md",
    "CLAUDE.md",
    "docs/conventions/core.md",
    "docs/conventions/testing.md",
    ".gitignore",
];
const AREAS: [&str; 2] = ["core", "testing"];

fn run(dir: &Path, program: &str, args: &[&str]) -> Output {
    let out = isolated(program)
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run the program");
    Output {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn git(dir: &Path, args: &[&str]) {
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let out = run(dir, "git", &[&identity[..], args].concat());
    assert_eq!(out.code, 0, "git {args:?}: {}", out.stderr);
}

fn repository(name: &str) -> TempDir {
    let tmp = TempDir::new(name);
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    tmp
}

fn init(dir: &Path) -> Output {
    run(dir, env!("CARGO_BIN_EXE_claude-hooks"), &["init"])
}

fn read(dir: &Path, path: &str) -> String {
    fs::read_to_string(dir.join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn write(dir: &Path, path: &str, text: &str) {
    let path = dir.join(path);
    fs::create_dir_all(path.parent().expect("a folder")).expect("make the folder");
    fs::write(path, text).expect("write the file");
}

fn rule(dir: &Path, area: &str) -> Option<String> {
    let link = dir.join(format!(".claude/rules/{area}-conventions.md"));
    let target = fs::read_link(link).ok()?;
    Some(target.display().to_string())
}

#[test]
fn an_empty_repository_gets_every_file_and_passes_the_config_check() {
    let tmp = repository("init-empty");
    let dir = tmp.path();
    git(dir, &["commit", "-q", "--allow-empty", "-m", "start"]);
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    for path in CREATED {
        assert!(!read(dir, path).is_empty(), "{path}");
    }
    assert_eq!(read(dir, "CLAUDE.md"), "@AGENTS.md\n");
    assert_eq!(read(dir, ".gitignore"), ".claude/bin/\n.worktrees/\n");
    for area in AREAS {
        let doc = format!("../../docs/conventions/{area}.md");
        assert_eq!(rule(dir, area), Some(doc));
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "set up"]);
    let check = ["check-agent-config", "HEAD~", "HEAD"];
    let out = run(dir, env!("CARGO_BIN_EXE_claude-hooks"), &check);
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn a_rerun_keeps_what_the_user_wrote() {
    let tmp = repository("init-rerun");
    let dir = tmp.path();
    assert_eq!(init(dir).code, 0);
    let mine = CREATED.map(|path| {
        let text = format!("{}mine\n", read(dir, path));
        write(dir, path, &text);
        text
    });
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(CREATED.map(|path| read(dir, path)), mine);
    assert!(!out.stderr.contains("created"), "{}", out.stderr);
}

#[test]
fn files_already_there_get_only_the_missing_line() {
    let tmp = repository("init-existing");
    let dir = tmp.path();
    write(dir, "CLAUDE.md", "# Mine");
    write(dir, ".gitignore", "node_modules");
    write(dir, "docs/conventions/core.md", "# My rules\n");
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(read(dir, "CLAUDE.md"), "# Mine\n@AGENTS.md\n");
    let ignored = "node_modules\n.claude/bin/\n.worktrees/\n";
    assert_eq!(read(dir, ".gitignore"), ignored);
    assert_eq!(read(dir, "docs/conventions/core.md"), "# My rules\n");
    // A doc with no `paths:` must have no rule.
    assert_eq!(rule(dir, "core"), None);
    assert!(rule(dir, "testing").is_some());

    write(dir, ".gitignore", "/.claude/bin\n/.worktrees\n");
    assert_eq!(init(dir).code, 0);
    assert_eq!(read(dir, ".gitignore"), "/.claude/bin\n/.worktrees\n");
}

#[test]
fn a_line_is_added_with_no_blank_line_before_it() {
    let tmp = repository("init-newline");
    let dir = tmp.path();
    write(dir, "CLAUDE.md", "");
    write(dir, ".gitignore", "node_modules\n");
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(read(dir, "CLAUDE.md"), "@AGENTS.md\n");
    let ignored = "node_modules\n.claude/bin/\n.worktrees/\n";
    assert_eq!(read(dir, ".gitignore"), ignored);
}

#[test]
fn a_claude_md_that_agents_md_links_to_gets_no_import_of_itself() {
    let tmp = repository("init-linked-agents");
    let dir = tmp.path();
    write(dir, "CLAUDE.md", "# Both\n");
    symlink("CLAUDE.md", dir.join("AGENTS.md")).expect("link AGENTS.md");
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(read(dir, "CLAUDE.md"), "# Both\n");
}

#[test]
fn a_file_git_ignores_is_named_and_refused() {
    let tmp = repository("init-ignored");
    let dir = tmp.path();
    write(dir, ".gitignore", ".claude/*\n");
    let out = init(dir);
    assert_eq!(out.code, 1, "{}", out.stderr);
    let named = "git ignores .claude/project.env, .claude/rules/core-conventions.md";
    assert!(out.stderr.contains(named), "{}", out.stderr);
}

#[test]
fn a_repository_git_cannot_read_is_an_error_not_nothing_ignored() {
    let tmp = TempDir::new("init-broken");
    write(tmp.path(), ".git", "gitdir: /nonexistent\n");
    let out = init(tmp.path());
    assert_eq!(out.code, 1, "{}", out.stderr);
    let failed = "git check-ignore failed";
    assert!(out.stderr.contains(failed), "{}", out.stderr);
}

#[test]
fn a_file_that_cannot_be_created_is_an_error_not_kept() {
    let tmp = repository("init-unwritable");
    let folder = tmp.path().join(".claude");
    fs::create_dir(&folder).expect("make .claude");
    let mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode));
    mode(0o555).expect("lock the folder");
    let out = init(tmp.path());
    mode(0o755).expect("unlock the folder");
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert!(!out.stderr.contains("kept"), "{}", out.stderr);
}

#[test]
fn an_argument_is_refused_and_nothing_is_written() {
    let tmp = repository("init-argument");
    let args = ["init", "--check"];
    let out = run(tmp.path(), env!("CARGO_BIN_EXE_claude-hooks"), &args);
    assert_eq!(out.code, 2, "{}", out.stderr);
    let left = fs::read_dir(tmp.path()).expect("list it").count();
    assert_eq!(left, 1, "only .git");
}

#[test]
fn nothing_is_written_through_a_link() {
    let tmp = repository("init-links");
    let dir = tmp.path();
    write(dir, "AGENTS.md", "# Both\n");
    symlink("AGENTS.md", dir.join("CLAUDE.md")).expect("link CLAUDE.md");
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(read(dir, "AGENTS.md"), "# Both\n");

    let (tmp, outside) = (repository("init-folder"), TempDir::new("outside"));
    symlink(outside.path(), tmp.path().join("docs")).expect("link docs");
    let out = init(tmp.path());
    assert_eq!(out.code, 1, "{}", out.stderr);
    let left = fs::read_dir(outside.path()).expect("list outside").count();
    assert_eq!(left, 0);
}

#[test]
fn a_folder_that_is_no_repository_root_is_refused() {
    let tmp = TempDir::new("init-nowhere");
    let out = init(tmp.path());
    assert_eq!(out.code, 1, "{}", out.stderr);
    let left = fs::read_dir(tmp.path()).expect("list it").count();
    assert_eq!(left, 0);
}

#[test]
fn the_templates_name_nothing_a_new_project_lacks() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    for entry in fs::read_dir(crate_dir.join("src/init")).expect("list the templates") {
        let path = entry.expect("a template").path();
        let text = fs::read_to_string(&path).expect("read the template");
        for absent in ["setup.sh", "adapt-to-project", "plugins/"] {
            assert!(!text.contains(absent), "{}: {absent}", path.display());
        }
    }
    // A key the profile here does not document is one the binary may not read.
    let keys = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| Some(line.split_once('=')?.0.to_owned()))
            .collect()
    };
    let documented = keys(&read(&crate_dir.join("../.."), ".claude/project.env"));
    for key in keys(&read(crate_dir, "src/init/project.env")) {
        assert!(documented.contains(&key), "{key}");
    }
}
