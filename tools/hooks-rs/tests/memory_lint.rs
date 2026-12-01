mod common;

use common::{hook, run, write, Output, TempDir};
use std::path::Path;

fn note(name: &str, body: &str) -> String {
    format!(
        "---\nname: {name}\ndescription: about {name}\nmetadata:\n  type: user\n---\n\n{body}\n"
    )
}

/// A memory directory holding `files`.
fn memory(test: &str, files: &[(&str, &str)]) -> TempDir {
    let tmp = TempDir::new(&format!("memory-{test}"));
    for (name, text) in files {
        write(&tmp.path().join(name), text);
    }
    tmp
}

fn lint(dir: &Path) -> Output {
    run(hook("memory-lint").arg(dir), "")
}

/// Each reported problem as `file:line: level`, without the directory and the message.
fn found(out: &Output, dir: &Path) -> Vec<String> {
    let prefix = format!("{}/", dir.display());
    out.stdout
        .lines()
        .map(|line| {
            let rest = line
                .strip_prefix(&prefix)
                .unwrap_or_else(|| panic!("no directory prefix: {line}"));
            let parts: Vec<&str> = rest.splitn(3, ": ").collect();
            assert_eq!(parts.len(), 3, "no message: {line}");
            format!("{}: {}", parts[0], parts[1])
        })
        .collect()
}

fn assert_report(dir: &Path, code: i32, problems: &[&str]) {
    let out = lint(dir);
    assert_eq!(found(&out, dir), problems, "{}", out.text());
    assert_eq!(out.code, code, "{}", out.text());
}

/// Lint a directory holding an index that lists `a.md`, and `a.md` itself with this text.
fn assert_note(test: &str, text: &str, code: i32, problems: &[&str]) {
    let tmp = memory(test, &[("MEMORY.md", "- [A](a.md)\n"), ("a.md", text)]);
    assert_report(tmp.path(), code, problems);
}

#[test]
fn passes_a_sound_directory_in_silence() {
    let tmp = memory(
        "sound",
        &[
            (
                "MEMORY.md",
                "# Index\n\n- [A](a.md): see [[b]]\n- [B](./b.md#part)\n",
            ),
            ("a.md", &note("a", "Linked to [[b]].")),
            ("b.md", &note("b", "Alone.")),
            (".hidden.md", "not a memory file"),
            ("notes.txt", "not a memory file"),
            ("sub.md/inner.txt", "a directory is not a memory file"),
        ],
    );
    let out = lint(tmp.path());
    assert_eq!((out.code, out.text()), (0, String::new()));
}

#[test]
fn passes_an_empty_directory() {
    let tmp = memory("empty", &[]);
    assert_report(tmp.path(), 0, &[]);
}

#[test]
fn reports_a_missing_index_once() {
    let tmp = memory(
        "no-index",
        &[("a.md", &note("a", "x")), ("b.md", &note("b", "x"))],
    );
    assert_report(tmp.path(), 1, &["MEMORY.md:1: error"]);
}

fn assert_index(test: &str, index: &str, code: i32, problems: &[&str]) {
    let tmp = memory(test, &[("MEMORY.md", index)]);
    assert_report(tmp.path(), code, problems);
}

#[test]
fn allows_an_index_of_200_lines() {
    assert_index("lines-200", &"x\n".repeat(200), 0, &[]);
}

#[test]
fn reports_an_index_of_201_lines_at_line_201() {
    assert_index(
        "lines-201",
        &"x\n".repeat(201),
        1,
        &["MEMORY.md:201: error"],
    );
}

#[test]
fn allows_an_index_of_25000_bytes() {
    let index = format!("{}\n", "x".repeat(24_999));
    assert_index("bytes-25000", &index, 0, &[]);
}

#[test]
fn reports_the_line_that_crosses_25000_bytes() {
    // Line 1 ends at byte 20,000, so line 2 holds the first byte that does not load.
    let index = format!("{}\n{}\nz\n", "x".repeat(19_999), "y".repeat(5_000));
    assert_index("bytes-25001", &index, 1, &["MEMORY.md:2: error"]);
}

#[test]
fn reports_a_link_to_a_missing_file() {
    assert_index(
        "dead",
        "# Index\n- [Gone](gone.md)\n",
        1,
        &["MEMORY.md:2: error"],
    );
}

#[test]
fn reports_a_link_to_a_directory() {
    let tmp = memory(
        "to-dir",
        &[("MEMORY.md", "- [Sub](sub)\n"), ("sub/x.txt", "x")],
    );
    assert_report(tmp.path(), 1, &["MEMORY.md:1: error"]);
}

#[test]
fn allows_urls_and_anchors_in_the_index() {
    let index = "[a](https://example.com/x.md) [b](#part) [c](mailto:someone@example.com)\n";
    assert_index("urls", index, 0, &[]);
}

#[test]
fn reads_a_titled_link_by_its_target() {
    let index = "- [A](a.md  \"t\")\n- [B](b.md \"the 'b' note\")\n- [C](c.md 'see (c)')\n";
    let tmp = memory(
        "titled",
        &[
            ("MEMORY.md", index),
            ("a.md", &note("a", "x")),
            ("b.md", &note("b", "x")),
            ("c.md", &note("c", "x")),
        ],
    );
    assert_report(tmp.path(), 0, &[]);
}

#[test]
fn reads_an_angle_bracket_target_without_its_brackets() {
    let index = "- [A]( <my note.md>)\n- [B](<b (2).md> \"t\")\n- [U](<https://example.com>)\n";
    let tmp = memory(
        "angled",
        &[
            ("MEMORY.md", index),
            ("my note.md", &note("a", "x")),
            ("b (2).md", &note("b", "x")),
        ],
    );
    assert_report(tmp.path(), 0, &[]);
}

#[test]
fn allows_a_link_to_a_file_outside_the_memory_files() {
    let tmp = memory(
        "other-file",
        &[
            ("MEMORY.md", "- [Log](sub/log.txt) [again](sub/log.txt)\n"),
            ("sub/log.txt", "x"),
        ],
    );
    assert_report(tmp.path(), 0, &[]);
}

#[test]
fn reports_a_file_the_index_does_not_list() {
    let tmp = memory(
        "unlisted",
        &[
            ("MEMORY.md", "- [A](a.md)\nb.md is only named\n"),
            ("a.md", &note("a", "x")),
            ("b.md", &note("b", "x")),
        ],
    );
    assert_report(tmp.path(), 1, &["b.md:1: error"]);
}

#[test]
fn reports_each_extra_link_to_a_file() {
    let tmp = memory(
        "twice",
        &[
            (
                "MEMORY.md",
                "- [A](a.md)\n- [Again](./a.md)\n- [More](a.md#part)\n",
            ),
            ("a.md", &note("a", "x")),
        ],
    );
    assert_report(tmp.path(), 1, &["MEMORY.md:2: error", "MEMORY.md:3: error"]);
}

#[test]
fn reports_a_file_without_frontmatter() {
    assert_note("bare", "Just text.\n", 1, &["a.md:1: error"]);
}

#[test]
fn reports_frontmatter_that_does_not_start_on_line_1() {
    let text = format!("\n{}", note("a", "x"));
    assert_note("late", &text, 1, &["a.md:1: error"]);
}

#[test]
fn reports_an_unclosed_frontmatter() {
    let text = "---\nname: a\ndescription: d\nmetadata:\n  type: user\n";
    assert_note("unclosed", text, 1, &["a.md:1: error"]);
}

#[test]
fn reports_a_missing_name() {
    let text = "---\ndescription: d\nmetadata:\n  type: user\n---\n";
    assert_note("no-name", text, 1, &["a.md:1: error"]);
}

#[test]
fn reports_an_empty_name_at_its_line() {
    let text = "---\nname: \"\"\ndescription: d\nmetadata:\n  type: user\n---\n";
    assert_note("empty-name", text, 1, &["a.md:2: error"]);
}

#[test]
fn reports_a_missing_description() {
    let text = "---\nname: a\nmetadata:\n  type: user\n---\n";
    assert_note("no-description", text, 1, &["a.md:1: error"]);
}

#[test]
fn reports_an_empty_description_at_its_line() {
    let text = "---\nname: a\ndescription:\nmetadata:\n  type: user\n---\n";
    assert_note("empty-description", text, 1, &["a.md:3: error"]);
}

#[test]
fn ignores_a_name_nested_under_another_key() {
    let text = "---\ndescription: d\nmetadata:\n  name: a\n  type: user\n---\n";
    assert_note("nested-name", text, 1, &["a.md:1: error"]);
}

#[test]
fn allows_each_of_the_four_types() {
    for kind in ["user", "feedback", "project", "reference"] {
        let text = format!(
            "---\nname: a\ndescription: d\nmetadata:\n  node_type: memory\n  type: \"{kind}\"\n---\n"
        );
        assert_note(&format!("type-{kind}"), &text, 0, &[]);
    }
}

#[test]
fn reports_an_unknown_type_at_its_line() {
    let text = "---\nname: a\ndescription: d\nmetadata:\n  type: note\n---\n";
    assert_note("bad-type", text, 1, &["a.md:5: error"]);
}

#[test]
fn reports_a_type_outside_metadata() {
    for (test, text) in [
        (
            "top-type",
            "---\nname: a\ndescription: d\ntype: user\n---\n",
        ),
        (
            "other-type",
            "---\nname: a\ndescription: d\nmetadata:\n  node_type: memory\nother:\n  type: user\n---\n",
        ),
        (
            "body-type",
            "---\nname: a\ndescription: d\nmetadata:\n---\n  type: user\n",
        ),
    ] {
        assert_note(test, text, 1, &["a.md:1: error"]);
    }
}

#[test]
fn warns_on_a_wiki_link_no_file_name_carries() {
    // `b` is the stem of the second file, whose name is `other`.
    let tmp = memory(
        "wiki",
        &[
            ("MEMORY.md", "- [A](a.md): [[nowhere]]\n- [B](b.md)\n"),
            ("a.md", &note("a", "See [[other]] and [[b]].")),
            ("b.md", &note("other", "x")),
        ],
    );
    assert_report(tmp.path(), 0, &["MEMORY.md:1: warning", "a.md:8: warning"]);
}

#[test]
fn exits_1_when_an_error_comes_with_a_warning() {
    let tmp = memory("both", &[("MEMORY.md", "[[nowhere]]\n[Gone](gone.md)\n")]);
    assert_report(
        tmp.path(),
        1,
        &["MEMORY.md:1: warning", "MEMORY.md:2: error"],
    );
}

#[test]
fn ignores_links_in_code() {
    let body = "Run `[[ -f x ]]` or ``[[y]]``.\n```sh\n[[ -n $z ]]\n```\n~~~~\n~~~\n[[w]]\n~~~~\n```inline``` then [[real]]";
    let index = "- [A](a.md) `[b](gone.md)`\n```\n[c](gone.md)\n[d](a.md)\n```\n";
    let tmp = memory("code", &[("MEMORY.md", index), ("a.md", &note("a", body))]);
    assert_report(tmp.path(), 0, &["a.md:16: warning"]);
}

fn assert_cannot_run(out: Output, says: &str) {
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains(says), "{}", out.text());
    assert_eq!(out.stdout, "");
}

#[test]
fn cannot_run_on_a_missing_directory() {
    let tmp = memory("missing-dir", &[]);
    let gone = tmp.path().join("gone");
    assert_cannot_run(lint(&gone), &gone.display().to_string());
}

#[test]
fn cannot_run_with_extra_arguments_or_a_flag() {
    let tmp = memory("arguments", &[]);
    let two = run(hook("memory-lint").arg(tmp.path()).arg(tmp.path()), "");
    assert_cannot_run(two, "usage:");
    let flag = run(
        hook("memory-lint").arg("--help").current_dir(tmp.path()),
        "",
    );
    assert_cannot_run(flag, "usage:");
}

/// A checkout `my_repo.v2` with one worktree, and the directory name Claude Code gives it.
fn checkout(test: &str) -> (TempDir, String) {
    let tmp = memory(
        test,
        &[
            ("my_repo.v2/.git/HEAD", "ref: refs/heads/main\n"),
            ("my_repo.v2/.worktrees/w/src/x.txt", "x"),
        ],
    );
    let main = tmp
        .path()
        .join("my_repo.v2")
        .canonicalize()
        .expect("resolve the checkout");
    let slug: String = main
        .display()
        .to_string()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    assert!(slug.ends_with("-my-repo-v2"), "{slug}");
    (tmp, slug)
}

/// A memory directory with one dead link, so a run shows which directory it read.
fn plant(config: &Path, slug: &str) {
    write(
        &config.join("projects").join(slug).join("memory/MEMORY.md"),
        "[Gone](gone.md)\n",
    );
}

#[test]
fn finds_the_home_directory_from_the_checkout_and_its_worktree() {
    let (tmp, slug) = checkout("home");
    let home = tmp.path().join("home");
    plant(&home.join(".claude"), &slug);
    let dir = home.join(".claude/projects").join(&slug).join("memory");
    for from in ["my_repo.v2", "my_repo.v2/.worktrees/w/src"] {
        let out = run(
            hook("memory-lint")
                .env("HOME", &home)
                .env("CLAUDE_CONFIG_DIR", "")
                .current_dir(tmp.path().join(from)),
            "",
        );
        assert_eq!(found(&out, &dir), ["MEMORY.md:1: error"], "{}", out.text());
        assert_eq!(out.code, 1, "{from}");
    }
}

#[test]
fn prefers_the_claude_config_dir() {
    let (tmp, slug) = checkout("config-dir");
    let config = tmp.path().join("config");
    plant(&config, &slug);
    let out = run(
        hook("memory-lint")
            .env("HOME", tmp.path().join("home"))
            .env("CLAUDE_CONFIG_DIR", &config)
            .current_dir(tmp.path().join("my_repo.v2")),
        "",
    );
    let dir = config.join("projects").join(&slug).join("memory");
    assert_eq!(found(&out, &dir), ["MEMORY.md:1: error"], "{}", out.text());
}

#[test]
fn names_the_default_directory_it_cannot_read() {
    let (tmp, slug) = checkout("no-default");
    let out = run(
        hook("memory-lint")
            .env("HOME", tmp.path().join("home"))
            .current_dir(tmp.path().join("my_repo.v2")),
        "",
    );
    assert_cannot_run(out, &format!("{slug}/memory"));
}

#[test]
fn cannot_run_without_a_checkout() {
    let tmp = memory("no-checkout", &[]);
    let out = run(
        hook("memory-lint")
            .env("HOME", tmp.path())
            .current_dir(tmp.path()),
        "",
    );
    assert_cannot_run(out, "no main checkout");
}
