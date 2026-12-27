//! `claude-hooks init` in a repository that holds none of this project's files.
mod common;

use common::{executable, isolated, sandbox_refuses, Output, Refused, TempDir};
use serde_json::Value;
use sha2::{Digest, Sha256};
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
    assert_eq!(read(dir, "CLAUDE.md"), "@AGENTS.md\n\n# Mine");
    let ignored = "node_modules\n.claude/bin/\n.worktrees/\n";
    assert_eq!(read(dir, ".gitignore"), ignored);
    assert_eq!(read(dir, "docs/conventions/core.md"), "# My rules\n");
    // A doc with no `paths:` must have no rule.
    assert_eq!(rule(dir, "core"), None);
    assert!(rule(dir, "testing").is_some());
    let named = "no rule for docs/conventions/core.md: it lists no `paths:` block list";
    assert!(out.stderr.contains(named), "{}", out.stderr);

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
fn a_linked_gitignore_is_not_reported_as_in_place() {
    let tmp = repository("init-linked-gitignore");
    let dir = tmp.path();
    let lines = "node_modules\n";
    write(dir, "ignored", lines);
    symlink("ignored", dir.join(".gitignore")).expect("link .gitignore");
    let (set_up, asked) = (init(dir), init_with(dir, "--check"));
    for out in [&set_up, &asked] {
        assert_eq!(out.code, 1, "{}", out.stderr);
        let why = "which git does not read";
        assert!(out.stderr.contains(why), "{}", out.stderr);
        assert!(!out.stderr.contains("kept .gitignore"), "{}", out.stderr);
        let line = "lacks the line .claude/bin/";
        assert!(!out.stderr.contains(line), "{}", out.stderr);
    }
    assert_eq!(read(dir, "ignored"), lines);
    // The other steps still run.
    assert!(rule(dir, "core").is_some());
    assert_eq!(json(&set_up.stdout), template("deny.json"));
}

#[test]
fn a_gitignore_that_is_no_file_is_not_reported_as_in_place() {
    let tmp = repository("init-folder-gitignore");
    let dir = tmp.path();
    fs::create_dir(dir.join(".gitignore")).expect("make the folder");
    let out = init(dir);
    assert_eq!(out.code, 1, "{}", out.stderr);
    let why = "which git does not read";
    assert!(out.stderr.contains(why), "{}", out.stderr);
    assert!(!out.stderr.contains("kept .gitignore"), "{}", out.stderr);
}

#[test]
fn an_import_written_another_way_gets_no_second_line() {
    let tmp = repository("init-imports");
    let dir = tmp.path();
    for text in [
        "@./AGENTS.md\n",
        "Read @AGENTS.md first.\n",
        "- @AGENTS.md\n",
        "* @AGENTS.md\n",
        "# Title\n\nSee it.\r\n@AGENTS.md\r\n",
        "@AGENTS.md\n`make` builds it.\n",
        "---\nkey: `v` [a]\n---\n@AGENTS.md\n",
        "\u{feff}@AGENTS.md\n",
    ] {
        write(dir, "CLAUDE.md", text);
        let out = init(dir);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(read(dir, "CLAUDE.md"), text);
        let asked = init_with(dir, "--check").stderr;
        assert!(!asked.contains("no @AGENTS.md import"), "{asked}");
    }
}

#[test]
fn a_file_with_no_sure_import_gets_the_line_at_the_top() {
    let tmp = repository("init-mentions");
    let dir = tmp.path();
    for text in [
        "```\n@AGENTS.md\n```\n",
        "````\n```\n@AGENTS.md\n````\n",
        "~~~\n```\n@AGENTS.md\n~~~\n",
        "Never write `@AGENTS.md` twice.\n",
        "@AGENTS.md.bak\n",
        "- step:\n\n  ```\n  @AGENTS.md\n  ```\n",
        "```\n```sh\n@AGENTS.md\n```\n",
        "Run `cat @AGENTS.md now`.\n",
        "Run `cat\n@AGENTS.md` now.\n",
        "``a ` b\n@AGENTS.md``\n",
        "<!--\n@AGENTS.md\n-->\n",
        "text <!--\n@AGENTS.md\n-->\n",
        "    cat @AGENTS.md\n",
        "> @AGENTS.md\n",
        "> ```\n> @AGENTS.md\n> ```\n",
        "- ```sh\n  ls\n  ```\n@AGENTS.md\n",
        "1. ```\n@AGENTS.md\n   ```\n",
        "```\nls\n",
        "<!-- unclosed\n",
        "~~~\n@AGENTS.md\n~~~\n",
        "  ~~~\n@AGENTS.md\n  ~~~\n",
        "\t@AGENTS.md\n",
        "-     cat @AGENTS.md\n",
        "- Write ` for a tick\n- Run `cat @AGENTS.md now`\n- End with `\n",
        "\\`a` @AGENTS.md `b`\n",
        "<details>\n```sh\nls\n\npwd\n```\n</details>\n\n@AGENTS.md\n",
        "<div>\n@AGENTS.md\n</div>\n",
        "[a]: @AGENTS.md\n",
        "[x]:\n@AGENTS.md\n",
        "See [x](/url \"read @AGENTS.md now\")\n",
        "![alt\n@AGENTS.md\nmore](x.png)\n",
        "Title\r\r    cat @AGENTS.md\n",
        "---\n@AGENTS.md\n",
        "see\u{a0}@AGENTS.md\n",
    ] {
        write(dir, "CLAUDE.md", text);
        let asked = init_with(dir, "--check").stderr;
        assert!(asked.contains("no @AGENTS.md import"), "{text:?}: {asked}");
        for _ in 0..2 {
            let out = init(dir);
            assert_eq!(out.code, 0, "{}", out.stderr);
            assert_eq!(read(dir, "CLAUDE.md"), format!("@AGENTS.md\n\n{text}"));
        }
    }
}

#[test]
fn the_line_goes_after_frontmatter_and_keeps_the_rest_of_the_file() {
    let tmp = repository("init-frontmatter");
    let dir = tmp.path();
    let claude = dir.join("CLAUDE.md");
    let cases: [(&[u8], &[u8]); 7] = [
        (
            b"---\r\nk: v\r\n---\r\n# Mine\r\n",
            b"---\r\nk: v\r\n---\r\n@AGENTS.md\n\n# Mine\r\n",
        ),
        (
            b"\xef\xbb\xbf---\nk: v\n---\n# Mine\n",
            b"\xef\xbb\xbf---\nk: v\n---\n@AGENTS.md\n\n# Mine\n",
        ),
        (b"\n# Mine\n", b"@AGENTS.md\n\n# Mine\n"),
        (
            b"---\nk: v\n---\n# Mine\n",
            b"---\nk: v\n---\n@AGENTS.md\n\n# Mine\n",
        ),
        (b"---\nk: v\n---", b"---\nk: v\n---\n@AGENTS.md\n"),
        (
            b"\xef\xbb\xbf\r\nMine \xff\r\n",
            b"\xef\xbb\xbf@AGENTS.md\n\r\nMine \xff\r\n",
        ),
        (b"---\nno end\n", b"@AGENTS.md\n\n---\nno end\n"),
    ];
    for (before, after) in cases {
        fs::write(&claude, before).expect("write CLAUDE.md");
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o640)).expect("set the mode");
        let out = init(dir);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(fs::read(&claude).expect("read CLAUDE.md"), after);
        let mode = fs::metadata(&claude).expect("stat CLAUDE.md").permissions();
        assert_eq!(mode.mode() & 0o777, 0o640);
    }
    // No temporary file stays behind.
    for entry in fs::read_dir(dir).expect("list the folder") {
        let name = entry.expect("an entry").file_name();
        assert!(!name.to_string_lossy().contains(".init-"), "{name:?}");
    }
}

#[test]
fn a_failed_replace_leaves_claude_md_and_no_file_of_its_own() {
    let tmp = repository("init-replace");
    let dir = tmp.path();
    assert_eq!(init(dir).code, 0);
    write(dir, "CLAUDE.md", "# Mine\n");
    let bin = env!("CARGO_BIN_EXE_claude-hooks");
    // No file may grow, and the signal for it is ignored, so the write fails.
    let full = "trap '' XFSZ; ulimit -f 0; exec \"$0\" init";
    let out = run(dir, "sh", &["-c", full, bin]);
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert_eq!(read(dir, "CLAUDE.md"), "# Mine\n");
    for entry in fs::read_dir(dir).expect("list the folder") {
        let name = entry.expect("an entry").file_name();
        assert!(!name.to_string_lossy().contains(".init-"), "{name:?}");
    }

    // `exec` keeps the shell's pid, so the temporary name is known.
    write(dir, "victim", "kept\n");
    let taken = "ln victim .CLAUDE.md.init-$$; exec \"$0\" init";
    let out = run(dir, "sh", &["-c", taken, bin]);
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert_eq!(read(dir, "victim"), "kept\n");
    assert_eq!(read(dir, "CLAUDE.md"), "# Mine\n");
}

#[test]
fn a_replace_cut_short_leaves_only_a_private_copy() {
    let tmp = repository("init-cut-short");
    let dir = tmp.path();
    assert_eq!(init(dir).code, 0);
    write(dir, "CLAUDE.md", "# Mine\n");
    let bin = env!("CARGO_BIN_EXE_claude-hooks");
    // The signal kills `init` at its first write, before it can clean up.
    let out = run(dir, "sh", &["-c", "ulimit -f 0; exec \"$0\" init", bin]);
    assert_ne!(out.code, 0, "{}", out.stderr);
    let left = fs::read_dir(dir)
        .expect("list the folder")
        .map(|entry| entry.expect("an entry"))
        .find(|entry| entry.file_name().to_string_lossy().contains(".init-"))
        .expect("the temporary file");
    let mode = left.metadata().expect("stat it").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(read(dir, "CLAUDE.md"), "# Mine\n");
}

#[test]
fn a_read_only_claude_md_is_left_unless_it_already_imports() {
    let tmp = repository("init-read-only");
    let dir = tmp.path();
    let claude = dir.join("CLAUDE.md");
    for (text, code) in [("# Mine\n", 1), ("@AGENTS.md\n", 0)] {
        let _ = fs::remove_file(&claude);
        fs::write(&claude, text).expect("write CLAUDE.md");
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o444)).expect("set the mode");
        let out = init(dir);
        assert_eq!(out.code, code, "{}", out.stderr);
        assert_eq!(read(dir, "CLAUDE.md"), text);
    }
}

#[test]
fn a_rule_that_is_not_the_expected_link_is_named_and_left() {
    let tmp = repository("init-wrong-rule");
    let dir = tmp.path();
    write(dir, ".claude/rules/core-conventions.md", "mine\n");
    let testing = dir.join(".claude/rules/testing-conventions.md");
    symlink("nowhere", testing).expect("link the rule");
    let out = init(dir);
    assert_eq!(out.code, 1, "{}", out.stderr);
    for area in AREAS {
        let named = format!(".claude/rules/{area}-conventions.md must be a symlink to");
        assert!(out.stderr.contains(&named), "{}", out.stderr);
    }
    assert!(!out.stderr.contains("kept .claude/rules"), "{}", out.stderr);
    assert_eq!(read(dir, ".claude/rules/core-conventions.md"), "mine\n");
    assert_eq!(rule(dir, "testing").as_deref(), Some("nowhere"));
}

#[test]
fn a_rule_beside_a_doc_with_no_paths_is_named() {
    let tmp = repository("init-stray-rule");
    let dir = tmp.path();
    assert_eq!(init(dir).code, 0);
    write(dir, "docs/conventions/core.md", "# My rules\n");
    let out = init(dir);
    assert_eq!(out.code, 1, "{}", out.stderr);
    let named = "has no paths:, so .claude/rules/core-conventions.md must not exist";
    assert!(out.stderr.contains(named), "{}", out.stderr);
    assert!(rule(dir, "core").is_some());
}

#[test]
fn a_file_git_ignores_is_named_and_refused() {
    let tmp = repository("init-ignored");
    let dir = tmp.path();
    write(dir, ".gitignore", ".claude/*\n");
    let out = init(dir);
    assert_eq!(out.code, 1, "{}", out.stderr);
    let named = "git ignores .claude/project.env, .claude/settings.json, .claude/rules/";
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
    // A git that fails has not said that a folder is not ignored.
    let claimed = "git does not ignore";
    assert!(!out.stderr.contains(claimed), "{}", out.stderr);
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
    let args = ["init", "--force"];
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

const SETTINGS: &str = ".claude/settings.json";

fn init_with(dir: &Path, flag: &str) -> Output {
    run(dir, env!("CARGO_BIN_EXE_claude-hooks"), &["init", flag])
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|error| panic!("{error}: {text}"))
}

/// Write the settings `init` printed, as the skill does; `false` where a worker's sandbox lets
/// no test write that file, so the caller skips.
fn accept(dir: &Path, printed: &str) -> bool {
    if sandbox_refuses(Refused::ClaudeSettings) {
        eprintln!("skipped: the sandbox refuses a .claude/settings.json write");
        return false;
    }
    write(dir, SETTINGS, printed);
    true
}

fn template(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/init")
        .join(name);
    json(&fs::read_to_string(path).expect("read the template"))
}

#[test]
fn a_repository_with_no_settings_gets_the_deny_rules_printed_and_not_written() {
    let tmp = repository("init-settings-new");
    let out = init(tmp.path());
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(json(&out.stdout), template("deny.json"));
    assert!(!tmp.path().join(SETTINGS).exists());
    let warned = "never by a redirect onto it";
    assert!(out.stderr.contains(warned), "{}", out.stderr);

    let out = init_with(tmp.path(), "--sandbox");
    // Literal: every value of the block is a guard.
    let block = serde_json::json!({
        "enabled": true,
        "failIfUnavailable": true,
        "allowUnsandboxedCommands": false,
        "filesystem": {"denyWrite": ["./.claude/bin", "./.claude/project.env", "./.git"]},
    });
    assert_eq!(json(&out.stdout)["sandbox"], block);
}

#[test]
fn the_deny_rules_are_this_repositorys_and_those_that_guard_the_binary() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut ours = json(&read(&root, SETTINGS))["permissions"]["deny"].clone();
    ours.as_array_mut().expect("a list").extend(
        [
            "Edit(/.claude/bin/**)",
            "Edit(/.claude/project.env)",
            "Edit(/.git)",
            "Edit(/.git/**)",
        ]
        .map(Value::from),
    );
    assert_eq!(template("deny.json")["permissions"]["deny"], ours);
}

const MINE: &str = r#"{
  "zeta": "mine",
  "sandbox": {
    "enabled": false
  },
  "permissions": {
    "deny": [
      "Read(mine)",
      "Edit(/.git)"
    ],
    "allow": []
  }
}
"#;

#[test]
fn the_printed_settings_keep_the_users_text_and_values() {
    let tmp = repository("init-settings-mine");
    let dir = tmp.path();
    if !accept(dir, MINE) {
        return;
    }
    let out = init_with(dir, "--sandbox");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(read(dir, SETTINGS), MINE);
    // Every line of the user's is still there, in order: only additions.
    let mut printed = out.stdout.lines();
    for line in MINE.lines() {
        let line = line.trim_end_matches(',');
        assert!(
            printed.any(|got| got.trim_end_matches(',') == line),
            "{line}: {}",
            out.stdout
        );
    }
    let merged = json(&out.stdout);
    assert_eq!(merged["sandbox"]["enabled"], false);
    assert_eq!(merged["sandbox"]["failIfUnavailable"], true);
    let kept = "kept sandbox.enabled false, the block asks true";
    assert!(out.stderr.contains(kept), "{}", out.stderr);
    let deny = merged["permissions"]["deny"].as_array().expect("a list");
    let wanted = template("deny.json");
    let wanted = wanted["permissions"]["deny"].as_array().expect("a list");
    assert_eq!(deny.len(), wanted.len() + 1);
    assert!(wanted.iter().all(|rule| deny.contains(rule)));

    write(dir, SETTINGS, &out.stdout);
    let again = init_with(dir, "--sandbox");
    assert_eq!(again.stdout, "", "{}", again.stderr);
    assert_eq!(read(dir, SETTINGS), out.stdout);
}

#[test]
fn settings_that_cannot_take_the_rules_are_an_error_and_nothing_is_printed() {
    let tmp = repository("init-settings-bad");
    let dir = tmp.path();
    for (text, why) in [
        ("{", "settings.json:"),
        ("[]", "is not a JSON object"),
        (
            r#"{"permissions":{"deny":"no"}}"#,
            "permissions.deny is not a list",
        ),
        (r#"{"permissions":1}"#, "permissions is not an object"),
        (r#"{"permissions":1,"permissions":{}}"#, "repeats a key"),
        (
            r#"{"permissions":{},"permissions":{"deny":[]}}"#,
            "repeats a key",
        ),
    ] {
        if !accept(dir, text) {
            return;
        }
        let out = init(dir);
        assert_eq!(out.code, 1, "{text}: {}", out.stderr);
        assert!(out.stderr.contains(why), "{text}: {}", out.stderr);
        assert_eq!(out.stdout, "", "{text}");
    }
}

#[test]
fn settings_that_cannot_be_read_are_an_error_not_a_new_file() {
    let tmp = repository("init-settings-unreadable");
    let dir = tmp.path();
    if !accept(dir, "{}") {
        return;
    }
    fs::write(dir.join(SETTINGS), b"\xff").expect("write the bytes");
    let out = init(dir);
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert_eq!(out.stdout, "");
}

#[test]
fn check_names_a_file_git_ignores() {
    let tmp = repository("init-check-ignored");
    write(tmp.path(), ".gitignore", ".claude/*\n");
    let out = init_with(tmp.path(), "--check");
    assert_eq!(out.code, 1, "{}", out.stderr);
    let named = "git ignores .claude/project.env";
    assert!(out.stderr.contains(named), "{}", out.stderr);
}

#[test]
fn check_asks_no_import_of_linked_files() {
    for (file, link) in [("CLAUDE.md", "AGENTS.md"), ("AGENTS.md", "CLAUDE.md")] {
        let tmp = repository("init-check-linked");
        write(tmp.path(), file, "# Both\n");
        symlink(file, tmp.path().join(link)).expect("link");
        let out = init_with(tmp.path(), "--check");
        let asked = out.stderr.contains("no @AGENTS.md import");
        assert!(!asked, "{file}: {}", out.stderr);
    }
}

#[test]
fn a_linked_worktree_gets_no_lines_of_the_main_checkout() {
    let tmp = repository("init-worktree");
    git(
        tmp.path(),
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    git(tmp.path(), &["worktree", "add", "-q", "tree"]);
    let out = init(&tmp.path().join("tree"));
    assert_eq!(out.code, 0, "{}", out.stderr);
    for line in ["() { ", "claudeMdExcludes"] {
        assert!(!out.stderr.contains(line), "{}", out.stderr);
    }
}

#[test]
fn check_names_each_thing_missing_and_writes_nothing() {
    let tmp = repository("init-check");
    let dir = tmp.path();
    let out = init_with(dir, "--check");
    assert_eq!(out.code, 1, "{}", out.stderr);
    for gap in [
        ".claude/project.env is missing",
        "CLAUDE.md has no @AGENTS.md import",
        ".gitignore lacks the line .claude/bin/",
        "lacks the deny rule Edit(/.git)",
    ] {
        assert!(out.stderr.contains(gap), "{gap}: {}", out.stderr);
    }
    assert_eq!(fs::read_dir(dir).expect("list it").count(), 1, "only .git");

    let printed = init(dir).stdout;
    if !accept(dir, &printed) {
        return;
    }
    let out = init_with(dir, "--check");
    assert_eq!(out.code, 0, "{}", out.stderr);

    let agents = read(dir, "AGENTS.md");
    write(
        dir,
        "AGENTS.md",
        "# Mine\n## Conventions\nnone\n## Next\n| a |\n",
    );
    let link = dir.join(".claude/rules/core-conventions.md");
    fs::remove_file(&link).expect("remove the rule");
    let out = init_with(dir, "--check");
    assert_eq!(out.code, 1, "{}", out.stderr);
    for gap in [
        "no table under ## Conventions",
        ".claude/rules/core-conventions.md must be a symlink",
    ] {
        assert!(out.stderr.contains(gap), "{gap}: {}", out.stderr);
    }
    write(dir, "AGENTS.md", &agents);
    assert!(!link.exists(), "check wrote the rule");
}

#[test]
fn the_printed_shell_functions_run_the_binary_from_anywhere() {
    let tmp = repository("init-it's quoted");
    let dir = tmp.path();
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let functions: Vec<&str> = out
        .stderr
        .lines()
        .filter(|line| line.contains("() { "))
        .collect();
    executable(
        &dir.join(".claude/bin/claude-hooks"),
        "#!/bin/sh\necho \"ran $*\"\n",
    );
    let script = format!("{}\ncd /\nlead --continue\nworkers", functions.join("\n"));
    let ran = run(dir, "sh", &["-c", &script]);
    assert_eq!(ran.stdout, "ran lead --continue\nran workers\n", "{script}");
    assert!(out.stderr.contains("claudeMdExcludes"), "{}", out.stderr);
}

#[test]
fn the_exclude_line_is_not_asked_twice() {
    let tmp = repository("init-excluded");
    let dir = tmp.path();
    if sandbox_refuses(Refused::ClaudeSettings) {
        eprintln!("skipped: the sandbox refuses a .claude settings write");
        return;
    }
    let local = r#"{"claudeMdExcludes": ["**/.worktrees/**"]}"#;
    write(dir, ".claude/settings.local.json", local);
    let out = init(dir);
    assert!(!out.stderr.contains("claudeMdExcludes"), "{}", out.stderr);
}

/// A plugin folder and a release that serves the binary under test, as `claude-hooks-setup`
/// reads them.
fn publish(at: &Path) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins/guards/scripts/claude-hooks-setup");
    fs::create_dir_all(at.join("plugin/scripts")).expect("make the plugin");
    fs::copy(script, at.join("plugin/scripts/claude-hooks-setup")).expect("copy the script");
    write(at, "plugin/PIN", "v9.9.9\n");
    let system = run(at, "uname", &["-s"]).stdout.trim().to_lowercase();
    let machine = run(at, "uname", &["-m"]).stdout.trim().to_owned();
    let asset = format!("claude-hooks-{system}-{machine}");
    let release = at.join("release/v9.9.9");
    fs::create_dir_all(&release).expect("make the release");
    fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), release.join(&asset)).expect("copy the binary");
    let bytes = fs::read(release.join(&asset)).expect("read the binary");
    let sum = Sha256::digest(bytes);
    write(&release, "SHA256SUMS", &format!("{sum:x}  {asset}\n"));
    // A `gh` that cannot verify, so no run meets the real one.
    executable(&at.join("bin/gh"), "#!/bin/sh\nexit 1\n");
}

#[test]
fn a_set_up_repository_has_working_guards() {
    let tmp = TempDir::new("init-guards");
    let (at, dir) = (tmp.path(), tmp.path().join("project"));
    publish(at);
    fs::create_dir(&dir).expect("make the project");
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "start"]);
    git(&dir, &["switch", "-q", "-c", "set-up"]);
    let setup = || {
        let fakes = std::iter::once(at.join("bin"));
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(fakes.chain(std::env::split_paths(&path)));
        let out = isolated("/bin/sh")
            .arg(at.join("plugin/scripts/claude-hooks-setup"))
            .current_dir(&dir)
            .env("PATH", path.expect("a PATH"))
            .env(
                "HOOKS_RELEASE_URL",
                format!("file://{}", at.join("release").display()),
            )
            .output()
            .expect("run the setup");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    setup();
    let bin = ".claude/bin/claude-hooks";
    let out = run(&dir, &format!("{}/{bin}", dir.display()), &["init"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    if !accept(&dir, &out.stdout) {
        return;
    }
    setup();

    let plugin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/guards");
    let hooks = json(&read(&plugin, "hooks/hooks.json"));
    let source = dir.join("src/a.ts").display().to_string();
    let mut ran = 0;
    for entry in hooks["hooks"]["PreToolUse"].as_array().expect("a list") {
        let tool = entry["matcher"].as_str().expect("a matcher");
        let tool = tool.split('|').next().expect("a tool");
        let input = serde_json::json!({
            "tool_name": tool,
            "cwd": dir,
            "tool_input": {"command": "git status", "file_path": source, "content": ""},
        });
        for hook in entry["hooks"].as_array().expect("a list") {
            let command = hook["command"].as_str().expect("a command");
            let mut sh = isolated("/bin/sh");
            sh.args(["-c", command])
                .current_dir(&dir)
                .env("CLAUDE_PROJECT_DIR", &dir);
            let out = common::run(&mut sh, &input.to_string());
            assert_eq!(out.code, 0, "{command}: {}", out.stderr);
            ran += 1;
        }
    }
    assert!(ran > 3, "{ran}");

    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "set up"]);
    for args in [
        &["init", "--check"][..],
        &["check-agent-config", "HEAD~", "HEAD"],
    ] {
        let out = run(&dir, &format!("{}/{bin}", dir.display()), args);
        assert_eq!(out.code, 0, "{args:?}: {}", out.stderr);
    }

    // pre-commit keeps local-only files out, pre-push wants a green verify run.
    write(&dir, "docs/scratch/note.md", "local\n");
    git(&dir, &["add", "-f", "docs/scratch/note.md"]);
    let commit = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let commit = [&commit[..], &["commit", "-m", "a note"]].concat();
    let out = run(&dir, "git", &commit);
    let said = out.stdout + &out.stderr;
    assert_ne!(out.code, 0, "{said}");
    assert!(said.contains("which is local-only"), "{said}");

    git(at, &["init", "-q", "--bare", "remote.git"]);
    let out = run(&dir, "git", &["push", "../remote.git", "set-up"]);
    let said = out.stdout + &out.stderr;
    assert_ne!(out.code, 0, "{said}");
    assert!(said.contains("no green verify run"), "{said}");

    // A push to the trunk is refused before git runs.
    let input = serde_json::json!({
        "tool_name": "Bash",
        "cwd": dir,
        "tool_input": {"command": "git push origin main"},
    });
    let mut guard = isolated(&format!("{}/{bin}", dir.display()));
    guard
        .arg("git-safety")
        .current_dir(&dir)
        .env("CLAUDE_PROJECT_DIR", &dir);
    let out = common::run(&mut guard, &input.to_string());
    assert_eq!(out.code, 2, "{}", out.stderr);
    let refused = "never push directly to main";
    assert!(out.stderr.contains(refused), "{}", out.stderr);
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

/// A shipped file names only `AGENTS.md` sections `init` writes. Missed: `§X of AGENTS.md`, the
/// second of `§A and §B`, a reference split over lines and prose without `§`.
#[test]
fn shipped_files_name_only_agents_md_sections_init_writes() {
    if common::is_a_copy() {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let template = read(&root, "tools/hooks-rs/src/init/agents-template.md");
    let reference = regex_lite::Regex::new(r"AGENTS\.md.{0,6}§(\w+)").expect("a pattern");
    let files = common::git_command(&root)
        .args(["ls-files", "plugins"])
        .output()
        .expect("run git");
    let mut seen = 0;
    for file in String::from_utf8_lossy(&files.stdout).lines() {
        for found in reference.captures_iter(&read(&root, file)) {
            let heading = format!("\n## {}", &found[1]);
            assert!(template.contains(&heading), "{file}: {}", &found[0]);
            seen += 1;
        }
    }
    assert!(seen > 0, "no reference found under plugins/");
}

/// Both runs fail and say `why` of `path`, and neither calls it kept.
fn refused(dir: &Path, path: &str, why: &str) {
    for out in [init(dir), init_with(dir, "--check")] {
        assert_eq!(out.code, 1, "{path}: {}", out.stderr);
        let named = format!("init: {path} {why}");
        assert!(out.stderr.contains(&named), "{named}: {}", out.stderr);
        let kept = format!("kept {path}");
        assert!(!out.stderr.contains(&kept), "{}", out.stderr);
        let raw = "git check-ignore failed";
        assert!(!out.stderr.contains(raw), "{}", out.stderr);
    }
}

#[test]
fn an_added_line_that_does_not_work_is_still_reported_as_added() {
    let tmp = repository("init-added-unworking");
    let dir = tmp.path();
    fs::create_dir(dir.join("elsewhere")).expect("make the folder");
    symlink("elsewhere", dir.join(".worktrees")).expect("link .worktrees");
    write(dir, ".gitignore", "");
    let out = init(dir);
    assert_eq!(out.code, 1, "{}", out.stderr);
    let added = out.stderr.matches("added a line to .gitignore").count();
    assert_eq!(added, 2, "{}", out.stderr);
}

#[test]
fn a_line_that_a_later_one_undoes_is_named() {
    for line in [".claude/bin/", ".worktrees/"] {
        let tmp = repository("init-negated");
        let dir = tmp.path();
        let text = format!(".claude/bin/\n.worktrees/\n!{line}\n");
        write(dir, ".gitignore", &text);
        let (set_up, asked) = (init(dir), init_with(dir, "--check"));
        for out in [&set_up, &asked] {
            assert_eq!(out.code, 1, "{line}: {}", out.stderr);
            let named = format!("git does not ignore {line}");
            assert_eq!(out.stderr.matches(&named).count(), 1, "{}", out.stderr);
        }
        // One `kept`, for the line that still works, and the later steps still run.
        let kept = set_up.stderr.matches("kept .gitignore").count();
        assert_eq!(kept, 1, "{}", set_up.stderr);
        assert!(rule(dir, "core").is_some(), "{line}");
        assert_eq!(read(dir, ".gitignore"), text);
    }
}

#[test]
fn a_folder_git_cannot_answer_for_is_named_not_kept() {
    let tmp = repository("init-linked-worktrees");
    let dir = tmp.path();
    fs::create_dir(dir.join("elsewhere")).expect("make the folder");
    symlink("elsewhere", dir.join(".worktrees")).expect("link .worktrees");
    write(dir, ".gitignore", ".claude/bin/\n.worktrees/\n");
    let (set_up, asked) = (init(dir), init_with(dir, "--check"));
    for out in [&set_up, &asked] {
        assert_eq!(out.code, 1, "{}", out.stderr);
        let named = "init: git cannot say whether it ignores .worktrees/";
        assert!(out.stderr.contains(named), "{}", out.stderr);
    }
    let kept = set_up.stderr.matches("kept .gitignore").count();
    assert_eq!(kept, 1, "{}", set_up.stderr);
}

#[test]
fn a_link_to_a_file_git_ignores_is_named() {
    let tmp = repository("init-ignored-target");
    let dir = tmp.path();
    write(dir, "private/A.md", "# Mine\n");
    write(dir, ".gitignore", "private/\n");
    symlink("private/A.md", dir.join("AGENTS.md")).expect("link AGENTS.md");
    for out in [init(dir), init_with(dir, "--check")] {
        assert_eq!(out.code, 1, "{}", out.stderr);
        let named = "git ignores private/A.md";
        assert!(out.stderr.contains(named), "{}", out.stderr);
    }
}

const NOT_STRAIGHT: &str = "does not point straight at its file";

#[test]
fn a_link_in_a_folder_to_a_file_git_ignores_is_named() {
    let tmp = repository("init-ignored-nested-target");
    let dir = tmp.path();
    write(dir, "docs/conventions/notes.md", "# Mine\n");
    write(dir, ".gitignore", "docs/conventions/notes.md\n");
    let doc = dir.join("docs/conventions/core.md");
    symlink("notes.md", doc).expect("link the doc");
    let out = init_with(dir, "--check");
    let named = "git ignores docs/conventions/notes.md";
    assert!(out.stderr.contains(named), "{}", out.stderr);
}

#[test]
fn a_linked_settings_file_is_named() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        eprintln!("skipped: the sandbox refuses a .claude/settings.json write");
        return;
    }
    // Each case: a target git ignores, then one in a submodule.
    for target in ["private/settings.json", "shared/notes.md"] {
        let tmp = repository("init-linked-settings");
        let dir = tmp.path();
        submodule(dir, "shared");
        write(dir, ".gitignore", "private/\n");
        write(dir, target, "{}");
        fs::create_dir_all(dir.join(".claude")).expect("make .claude");
        let to = format!("../{target}");
        symlink(to, dir.join(SETTINGS)).expect("link the settings");
        refused(dir, SETTINGS, LINK_AT_LAUNCH);
    }
}

#[test]
fn a_link_that_does_not_point_straight_at_its_file_is_named() {
    let doc = "docs/conventions/core.md";
    // Each case: the links to make, as (link, target), and the file that is named.
    let cases: [&[(&str, &str)]; 5] = [
        // Through another link, ignored or not, absolute or not.
        &[
            ("private/hop.md", "../real.md"),
            ("AGENTS.md", "private/hop.md"),
        ],
        &[("docs/conventions/hop.md", "ABSOLUTE"), (doc, "hop.md")],
        // Through a linked folder of the target.
        &[
            ("shared", "ABSOLUTE_FOLDER"),
            ("AGENTS.md", "shared/real.md"),
        ],
        // Out of the repository and back.
        &[("AGENTS.md", "../NAME/real.md")],
        // A `..` after a folder.
        &[("AGENTS.md", "private/../real.md")],
    ];
    for links in cases {
        let tmp = repository("init-not-straight");
        let dir = tmp.path();
        write(dir, "real.md", "# Mine\n");
        write(dir, ".gitignore", "private/\n");
        for folder in ["private", "docs/conventions"] {
            fs::create_dir_all(dir.join(folder)).expect("make the folder");
        }
        let name = dir.file_name().expect("a name").to_str().expect("UTF-8");
        for (link, to) in links {
            let to = match *to {
                "ABSOLUTE" => dir.join("real.md").display().to_string(),
                "ABSOLUTE_FOLDER" => dir.display().to_string(),
                to => to.replace("NAME", name),
            };
            symlink(to, dir.join(link)).expect("make the link");
        }
        let (path, _) = links[links.len() - 1];
        refused(dir, path, NOT_STRAIGHT);
    }
}

#[test]
fn a_loop_of_links_is_named() {
    let tmp = repository("init-loop");
    let dir = tmp.path();
    symlink("hop.md", dir.join("AGENTS.md")).expect("link AGENTS.md");
    symlink("AGENTS.md", dir.join("hop.md")).expect("link the hop");
    refused(dir, "AGENTS.md", "is a link to nothing");
}

#[test]
fn a_link_into_another_repository_is_named_and_git_is_not_asked() {
    let tmp = repository("init-submodule");
    let dir = tmp.path();
    write(dir, "shared/AGENTS.md", "# Shared\n");
    git(&dir.join("shared"), &["init", "-q"]);
    symlink("shared/AGENTS.md", dir.join("AGENTS.md")).expect("link AGENTS.md");
    let why = "leads into another repository";
    refused(dir, "AGENTS.md", why);
}

const DOCS: [&str; 2] = ["docs/conventions/core.md", "docs/conventions/testing.md"];

#[test]
fn a_file_behind_a_linked_folder_is_named_and_nothing_is_written() {
    // Each case: the files behind `docs`, a link to `other` or, with none, to nothing.
    for files in [Some(&DOCS[..]), Some(&[]), None] {
        let tmp = repository("init-linked-folder");
        let dir = tmp.path();
        if let Some(files) = files {
            fs::create_dir(dir.join("other")).expect("make the folder");
            for file in files {
                write(dir, &file.replace("docs", "other"), "# Mine\n");
            }
        }
        symlink("other", dir.join("docs")).expect("link docs");
        for doc in DOCS {
            refused(dir, doc, "is behind a linked folder");
        }
        assert!(!dir.join("AGENTS.md").exists(), "{files:?}");
    }
}

#[test]
fn a_file_in_a_submodule_is_named() {
    let tmp = repository("init-file-submodule");
    let dir = tmp.path();
    submodule(dir, "docs");
    write(dir, DOCS[0], "# Mine\n");
    for doc in DOCS {
        refused(dir, doc, "leads into another repository");
    }
    assert!(!dir.join(DOCS[1]).exists());
}

#[test]
fn git_is_not_asked_when_every_file_is_named() {
    let tmp = repository("init-all-named");
    let dir = tmp.path();
    submodule(dir, ".claude");
    for link in ["AGENTS.md", "CLAUDE.md", "docs"] {
        symlink("nowhere", dir.join(link)).expect("link to nothing");
    }
    refused(dir, SETTINGS, "leads into another repository");
}

// Elsewhere the disk folds case, and such a link is refused as not straight.
#[cfg(target_os = "linux")]
#[test]
fn a_link_into_a_git_folder_of_another_case_is_named() {
    let tmp = repository("init-link-git-case");
    let dir = tmp.path();
    write(dir, ".GIT/notes.md", "# Mine\n");
    symlink(".GIT/notes.md", dir.join("AGENTS.md")).expect("link AGENTS.md");
    refused(dir, "AGENTS.md", "leads into .git");
}

#[test]
fn a_link_into_the_git_folder_is_named() {
    for (link, to) in [("AGENTS.md", ".git/HEAD"), ("CLAUDE.md", ".git/config")] {
        let tmp = repository("init-link-git");
        let dir = tmp.path();
        symlink(to, dir.join(link)).expect("link into .git");
        refused(dir, link, "leads into .git");
    }
}

const RULES: [&str; 2] = [
    ".claude/rules/core-conventions.md",
    ".claude/rules/testing-conventions.md",
];

#[test]
fn a_submodule_that_is_not_checked_out_is_named_and_nothing_is_written() {
    // Each case: the gitlink, whether its empty folder is there, and what is named in it.
    let cases = [
        ("docs", true, DOCS),
        (".claude/rules", false, RULES),
        (".claude", true, RULES),
    ];
    for (folder, there, named) in cases {
        let tmp = repository("init-unchecked-submodule");
        let dir = tmp.path();
        let entry = format!("160000,{},{folder}", "1".repeat(40));
        git(dir, &["update-index", "--add", "--cacheinfo", &entry]);
        if there {
            fs::create_dir_all(dir.join(folder)).expect("make the folder");
        }
        for path in named {
            refused(dir, path, "leads into another repository");
        }
        for written in ["AGENTS.md", ".gitignore", ".claude/project.env"] {
            assert!(!dir.join(written).exists(), "{folder}: {written}");
        }
    }
}

#[test]
fn a_rule_behind_a_linked_folder_is_named_and_nothing_is_written() {
    // Each case: the linked folder, and whether its target already holds the rules.
    for (folder, holds) in [
        (".claude", false),
        (".claude/rules", false),
        (".claude/rules", true),
    ] {
        let tmp = repository("init-linked-rules");
        let dir = tmp.path();
        fs::create_dir(dir.join("other")).expect("make the folder");
        let link = dir.join(folder);
        fs::create_dir_all(link.parent().expect("a parent")).expect("make the parent");
        let up = "../".repeat(folder.matches('/').count());
        symlink(format!("{up}other"), link).expect("link the folder");
        if holds {
            for (rule, doc) in RULES.iter().zip(DOCS) {
                write(dir, doc, "---\npaths:\n  - \"**\"\n---\n");
                let name = Path::new(rule).file_name().expect("a name");
                let at = dir.join("other").join(name);
                symlink(format!("../../{doc}"), at).expect("link the rule");
            }
        }
        for rule in RULES {
            refused(dir, rule, "is behind a linked folder");
        }
        let asked = init_with(dir, "--check");
        for rule in RULES {
            let lines = asked.stderr.matches(&format!("init: {rule} ")).count();
            assert_eq!(lines, 1, "{}", asked.stderr);
        }
        assert!(!dir.join("AGENTS.md").exists(), "{folder}");
        let made = fs::read_dir(dir.join("other")).expect("read the folder");
        assert_eq!(made.count(), if holds { 2 } else { 0 }, "{folder}");
    }
}

#[test]
fn check_gives_a_rule_behind_a_linked_folder_one_line() {
    let tmp = repository("init-linked-rules-one-line");
    let dir = tmp.path();
    fs::create_dir(dir.join("other")).expect("make the folder");
    fs::create_dir(dir.join(".claude")).expect("make .claude");
    symlink("../other", dir.join(".claude/rules")).expect("link the rules");
    for doc in DOCS {
        write(dir, doc, "---\npaths:\n  - \"**\"\n---\n");
    }
    let asked = init_with(dir, "--check");
    for rule in RULES {
        let lines = asked.stderr.matches(&format!("init: {rule} ")).count();
        assert_eq!(lines, 1, "{}", asked.stderr);
    }
}

#[test]
fn a_folder_the_index_still_holds_as_a_link_is_no_submodule() {
    let tmp = repository("init-stale-link-entry");
    let dir = tmp.path();
    symlink("nowhere", dir.join("docs")).expect("link docs");
    git(dir, &["add", "docs"]);
    fs::remove_file(dir.join("docs")).expect("remove the link");
    let out = init(dir);
    assert!(!out.stderr.contains("another repository"), "{}", out.stderr);
    assert!(dir.join(DOCS[0]).is_file(), "{}", out.stderr);
}

#[test]
fn a_doc_with_no_paths_has_no_rule_to_name() {
    let tmp = repository("init-linked-rules-no-paths");
    let dir = tmp.path();
    fs::create_dir_all(dir.join(".claude")).expect("make .claude");
    symlink("nowhere", dir.join(".claude/rules")).expect("link the rules");
    write(dir, DOCS[0], "# Mine\n");
    let out = init_with(dir, "--check");
    assert!(!out.stderr.contains(RULES[0]), "{}", out.stderr);
    assert!(out.stderr.contains(RULES[1]), "{}", out.stderr);
}

#[test]
fn check_names_the_other_gaps_beside_settings_it_cannot_read() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        eprintln!("skipped: the sandbox refuses a .claude/settings.json write");
        return;
    }
    let tmp = repository("init-check-bad-settings");
    let dir = tmp.path();
    write(dir, SETTINGS, "{");
    let out = init_with(dir, "--check");
    assert_eq!(out.code, 1, "{}", out.stderr);
    for named in ["AGENTS.md is missing", ".claude/settings.json: EOF"] {
        assert!(out.stderr.contains(named), "{named}: {}", out.stderr);
    }
}

/// A nested repository at `folder`, added to the one at `dir` as a submodule is: its `.git` is a
/// file, and the gitlink in the index is what makes `git check-ignore` refuse its paths.
fn submodule(dir: &Path, folder: &str) {
    let apart = ["--separate-git-dir", ".git/shared-repo", folder];
    git(dir, &[&["init", "-q"][..], &apart].concat());
    write(dir, &format!("{folder}/notes.md"), "# Shared\n");
    git(&dir.join(folder), &["add", "notes.md"]);
    git(&dir.join(folder), &["commit", "-q", "-m", "start"]);
    git(dir, &["add", folder]);
}

#[test]
fn a_claude_md_linked_into_a_submodule_is_named_and_git_is_not_asked() {
    let tmp = repository("init-claude-submodule");
    let dir = tmp.path();
    submodule(dir, "shared");
    symlink("shared/notes.md", dir.join("CLAUDE.md")).expect("link CLAUDE.md");
    refused(dir, "CLAUDE.md", "leads into another repository");
}

#[test]
fn a_link_inside_another_repository_is_named() {
    let tmp = repository("init-link-nested");
    let dir = tmp.path();
    write(dir, "real.md", "# Mine\n");
    write(dir, "docs/conventions/testing.md", "# Mine\n");
    git(&dir.join("docs/conventions"), &["init", "-q"]);
    let doc = "docs/conventions/core.md";
    symlink("../../real.md", dir.join(doc)).expect("link the doc");
    let out = init_with(dir, "--check");
    let named = format!("init: {doc} leads into another repository");
    assert!(out.stderr.contains(&named), "{}", out.stderr);
}

#[test]
fn a_claude_md_linked_to_a_linked_agents_md_is_kept() {
    for to in ["AGENTS.md", "./AGENTS.md"] {
        let tmp = repository("init-chain");
        let dir = tmp.path();
        write(dir, "shared/AGENTS.md", "# Shared\n");
        symlink("shared/AGENTS.md", dir.join("AGENTS.md")).expect("link AGENTS.md");
        symlink(to, dir.join("CLAUDE.md")).expect("link CLAUDE.md");
        let out = init(dir);
        assert_eq!(out.code, 0, "{to}: {}", out.stderr);
        assert!(out.stderr.contains("kept CLAUDE.md"), "{}", out.stderr);
    }
}

#[test]
fn check_names_a_claude_md_linked_to_an_agents_md_that_will_not_work() {
    // Each case: what CLAUDE.md links to, what AGENTS.md links to, and why CLAUDE.md fails.
    // For a `/` after a file, macOS and Linux differ on the reason.
    for (to, agents, why) in [
        ("AGENTS.md", Some("hop.md"), NOT_STRAIGHT),
        ("AGENTS.md", None, "is a link to nothing"),
        ("AGENTS.md/", Some("real.md"), "is "),
    ] {
        let tmp = repository("init-bad-chain");
        let dir = tmp.path();
        write(dir, "real.md", "# Mine\n");
        symlink("real.md", dir.join("hop.md")).expect("link the hop");
        if let Some(agents) = agents {
            symlink(agents, dir.join("AGENTS.md")).expect("link AGENTS.md");
        }
        symlink(to, dir.join("CLAUDE.md")).expect("link CLAUDE.md");
        let out = init_with(dir, "--check");
        let named = format!("init: CLAUDE.md {why}");
        assert!(out.stderr.contains(&named), "{named}: {}", out.stderr);
    }
}

#[test]
fn a_link_that_starts_with_a_dot_is_kept() {
    let tmp = repository("init-dot-link");
    let dir = tmp.path();
    write(dir, "shared/AGENTS.md", "# Shared\n");
    symlink("./shared/AGENTS.md", dir.join("AGENTS.md")).expect("link AGENTS.md");
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stderr.contains("kept AGENTS.md"), "{}", out.stderr);
}

#[test]
fn an_agents_md_linked_to_another_claude_md_still_gets_the_import() {
    let tmp = repository("init-namesake-agents");
    let dir = tmp.path();
    write(dir, "CLAUDE.md", "# Mine\n");
    write(dir, "other/CLAUDE.md", "# Theirs\n");
    symlink("other/CLAUDE.md", dir.join("AGENTS.md")).expect("link AGENTS.md");
    let asked = init_with(dir, "--check").stderr;
    assert!(asked.contains("no @AGENTS.md import"), "{asked}");
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(read(dir, "CLAUDE.md"), "@AGENTS.md\n\n# Mine\n");
}

#[test]
fn a_tracked_file_under_an_ignored_folder_is_no_gap() {
    let tmp = repository("init-tracked");
    let dir = tmp.path();
    write(dir, ".gitignore", ".claude/bin/\n.worktrees/\n");
    write(dir, ".claude/bin/tool", "x\n");
    git(dir, &["add", "-f", ".claude/bin/tool"]);
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn a_file_that_cannot_be_looked_at_is_named_before_anything_is_written() {
    let tmp = repository("init-docs-file");
    let dir = tmp.path();
    write(dir, "docs", "");
    for out in [init(dir), init_with(dir, "--check")] {
        assert_eq!(out.code, 1, "{}", out.stderr);
        let named = "init: docs/conventions/core.md: ";
        assert!(out.stderr.contains(named), "{}", out.stderr);
    }
    assert!(!dir.join("AGENTS.md").exists());
}

#[test]
fn a_line_with_leading_spaces_counts_as_absent() {
    let tmp = repository("init-spaced");
    let dir = tmp.path();
    write(dir, ".gitignore", "  .claude/bin/\n.worktrees/  \n");
    let asked = init_with(dir, "--check").stderr;
    let lacks = "lacks the line .claude/bin/";
    assert!(asked.contains(lacks), "{asked}");
    assert!(!asked.contains("git does not ignore"), "{asked}");
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let added = "  .claude/bin/\n.worktrees/  \n.claude/bin/\n";
    assert_eq!(read(dir, ".gitignore"), added);
}

const PROFILE: &str = ".claude/project.env";

const LINK_AT_LAUNCH: &str = "is a link, which the worker launch refuses";

#[test]
fn each_file_that_will_not_work_is_named_before_anything_is_written() {
    let outside = TempDir::new("init-elsewhere");
    write(outside.path(), "file", "@AGENTS.md\n");
    let out_of_tree = outside.path().join("file");
    let name = outside
        .path()
        .file_name()
        .expect("a name")
        .to_string_lossy();
    let own = [
        PROFILE,
        "AGENTS.md",
        "docs/conventions/core.md",
        "docs/conventions/testing.md",
    ];
    for path in own {
        let up = "../".repeat(path.matches('/').count() + 1);
        for case in ["folder", "dangling", "absolute", "outside"] {
            let tmp = repository("init-unfit");
            let dir = tmp.path();
            let at = dir.join(path);
            fs::create_dir_all(at.parent().expect("a folder")).expect("make the folder");
            let why = match case {
                "folder" => {
                    fs::create_dir(&at).expect("make the folder");
                    "is not a file"
                }
                "dangling" => {
                    symlink("nowhere", &at).expect("link");
                    "is a link to nothing"
                }
                "absolute" => {
                    symlink(&out_of_tree, &at).expect("link");
                    "is an absolute link"
                }
                _ => {
                    symlink(format!("{up}{name}/file"), &at).expect("link");
                    "leads out of the repository"
                }
            };
            let linked = path == PROFILE && case != "folder";
            refused(dir, path, if linked { LINK_AT_LAUNCH } else { why });
            assert!(!dir.join("CLAUDE.md").exists(), "{path} {case}");
            assert!(!dir.join(".gitignore").exists(), "{path} {case}");
        }
    }
}

#[test]
fn every_bad_file_is_named_at_once() {
    let tmp = repository("init-all-bad");
    let dir = tmp.path();
    symlink("CLAUDE.md", dir.join("AGENTS.md")).expect("link AGENTS.md");
    fs::create_dir_all(dir.join("docs/conventions/core.md")).expect("make the folder");
    for _ in 0..2 {
        let out = init(dir);
        assert_eq!(out.code, 1, "{}", out.stderr);
        for named in [
            "AGENTS.md is a link to nothing",
            "docs/conventions/core.md is not a file",
        ] {
            assert!(out.stderr.contains(named), "{}", out.stderr);
        }
        assert!(!dir.join("CLAUDE.md").exists());
        assert!(!dir.join("docs/conventions/testing.md").exists());
    }
}

#[test]
fn a_link_inside_the_repository_is_kept_except_at_project_env() {
    let tmp = repository("init-inside-links");
    let dir = tmp.path();
    write(dir, "shared/core.md", "# Mine\n");
    fs::create_dir_all(dir.join("docs/conventions")).expect("make the folder");
    symlink("../../shared/core.md", dir.join("docs/conventions/core.md")).expect("link the doc");
    let out = init(dir);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let kept = "kept docs/conventions/core.md";
    assert!(out.stderr.contains(kept), "{}", out.stderr);

    write(dir, "shared/env", "");
    fs::remove_file(dir.join(PROFILE)).expect("remove the profile");
    symlink("../shared/env", dir.join(PROFILE)).expect("link the profile");
    refused(dir, PROFILE, LINK_AT_LAUNCH);
}

#[test]
fn a_claude_md_that_will_not_work_is_named() {
    let outside = TempDir::new("init-claude-elsewhere");
    write(outside.path(), "file", "@AGENTS.md\n");
    for case in ["folder", "dangling", "absolute", "elsewhere", "namesake"] {
        let tmp = repository("init-bad-claude");
        let dir = tmp.path();
        let at = dir.join("CLAUDE.md");
        let other = "links to a file other than AGENTS.md";
        let why = match case {
            "folder" => {
                fs::create_dir(&at).expect("make the folder");
                "is not a file"
            }
            "dangling" => {
                symlink("nowhere", &at).expect("link");
                "is a link to nothing"
            }
            "absolute" => {
                symlink(outside.path().join("file"), &at).expect("link");
                "is an absolute link"
            }
            "elsewhere" => {
                write(dir, "notes.md", "@AGENTS.md\n");
                symlink("notes.md", &at).expect("link");
                other
            }
            _ => {
                write(dir, "other/AGENTS.md", "@AGENTS.md\n");
                symlink("other/AGENTS.md", &at).expect("link");
                other
            }
        };
        refused(dir, "CLAUDE.md", why);
        // The other steps still run.
        assert!(rule(dir, "core").is_some(), "{case}");
    }
}
