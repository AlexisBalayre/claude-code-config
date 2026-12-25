mod common;

use common::{git, git_stdout, hook, run, write, Output, TempDir};
use std::path::Path;

const GOOD: &str = "## Goal\n\nShip it.\n\n## What changed\n\n- A file.\n\n## Done\n\n- [x] It works: a test.\n\n## Merge danger\n\nNone.\n\nCloses #1\n\nProof: test: it_works\n";

fn check(dir: &Path, body: &str, branch: Option<&str>) -> Output {
    let file = dir.join("pr.md");
    write(&file, body);
    let mut command = hook("ready-check");
    command.arg("--body-file").arg(&file).current_dir(dir);
    if let Some(branch) = branch {
        command.args(["--branch", branch]);
    }
    run(&mut command, "")
}

fn body_row(name: &str, body: &str) -> String {
    let tmp = TempDir::new(name);
    let out = check(tmp.path(), body, None);
    out.stdout
        .lines()
        .find(|line| line.contains(" body: "))
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn passes_a_good_body_with_no_pr() {
    let tmp = TempDir::new("rcd-good");
    let out = check(tmp.path(), GOOD, None);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (
            0,
            "PASS body: the four headings, the closing line and the Proof line are there, with no \"Generated with\" footer\n\
             PASS dashes: no U+2014 or U+2013 in the body\n\
             VERDICT: PASS\n"
        ),
        "{}",
        out.stderr
    );
}

#[test]
fn takes_each_closing_line() {
    for (at, line) in ["Part of #1", "Refs #12", "No issue"].iter().enumerate() {
        let body = GOOD.replace("Closes #1", line);
        let row = body_row(&format!("rcd-closing-{at}"), &body);
        assert!(row.starts_with("PASS body:"), "{line}: {row}");
    }
}

const NO_CLOSING: &str = "FAIL body: no \"Closes #N\", \"Part of #N\", \"Refs #N\" or \"No issue\" line of its own, with no period, after the Merge danger heading";

#[test]
fn fails_each_layout_error_and_exits_1() {
    let cases = [
        (
            GOOD.replace("## Done", "## Other"),
            "FAIL body: no ## Done heading",
        ),
        (GOOD.replace("Closes #1\n\n", ""), NO_CLOSING),
        (GOOD.replace("Closes #1", "Closes #1."), NO_CLOSING),
        (GOOD.replace("Closes #1", "Closes #1 and more"), NO_CLOSING),
        (
            GOOD.replace("Closes #1\n\n", "")
                .replace("## Done", "Closes #1\n\n## Done"),
            NO_CLOSING,
        ),
        (
            GOOD.replace("\nProof: test: it_works\n", ""),
            "FAIL body: no \"Proof: <test|check|removal>: <evidence>\" line after a blank line",
        ),
        (
            GOOD.replace(
                "Closes #1\n\nProof: test: it_works\n",
                "Proof: test: it_works\n\nCloses #1\n",
            ),
            "FAIL body: the Proof line is not the last line of the body",
        ),
        (
            format!("{GOOD}\nA last word.\n"),
            "FAIL body: the Proof line is not the last line of the body",
        ),
        (GOOD.replace("Closes #1", "No issue."), NO_CLOSING),
        (GOOD.replace("Closes #1", "Refs #"), NO_CLOSING),
        (GOOD.replace("Closes #1", "No issue now"), NO_CLOSING),
        (
            format!("{GOOD}\nGenerated with a tool\n"),
            "FAIL body: a \"Generated with\" footer",
        ),
    ];
    for (body, want) in cases {
        let tmp = TempDir::new("rcd-bad");
        let out = check(tmp.path(), &body, None);
        assert_eq!(out.code, 1, "{body}");
        assert_eq!(body_row("rcd-bad-row", &body), want, "{body}");
        assert!(out.stdout.ends_with("VERDICT: FAIL\n"), "{}", out.stdout);
    }
}

#[test]
fn fails_a_dash_in_the_body() {
    let tmp = TempDir::new("rcd-dash");
    let out = check(tmp.path(), &format!("{GOOD}a \u{2014} b\n"), None);
    assert_eq!(out.code, 1);
    assert!(
        out.stdout.contains("FAIL dashes: 1 U+2014 in the body"),
        "{}",
        out.stdout
    );
}

#[test]
fn exits_2_on_a_missing_file_and_on_a_bad_form() {
    let tmp = TempDir::new("rcd-usage");
    let out = run(
        hook("ready-check")
            .args(["--body-file", "nope.md"])
            .current_dir(tmp.path()),
        "",
    );
    assert_eq!(out.code, 2, "{}", out.text());
    let out = run(hook("ready-check").args(["--branch", "x"]), "");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("--body-file"), "{}", out.stderr);
}

#[test]
fn exits_2_on_a_body_file_that_is_a_link() {
    let tmp = TempDir::new("rcd-link");
    write(&tmp.path().join("real.md"), GOOD);
    std::os::unix::fs::symlink(tmp.path().join("real.md"), tmp.path().join("pr.md"))
        .expect("plant the link");
    let out = run(
        hook("ready-check")
            .args(["--body-file", "pr.md"])
            .current_dir(tmp.path()),
        "",
    );
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("a link"), "{}", out.stderr);
}

#[test]
fn ignores_html_comments_in_the_body() {
    let template_tail =
        "\n<!-- One line: the door.\n     Proof: <test|check|removal>: <evidence> -->\n";
    let body = GOOD.replace("## Goal\n", "## Goal\n<!-- a comment -->\n") + template_tail;
    assert!(body_row("rcd-comment", &body).starts_with("PASS body:"));
}

// (e) Mutant: an unclosed comment kept as text. The block that opens a line and has no `-->`
// hides the rest of the body, as GitHub shows it: the first body passes, the second loses Proof.
#[test]
fn an_unclosed_comment_that_opens_a_line_hides_the_rest() {
    let unclosed = format!("{GOOD}<!--\nunclosed, hides this\n");
    assert!(body_row("rcd-open-comment", &unclosed).starts_with("PASS body:"));
    let hides_proof = GOOD.replace("Proof:", "<!--\nProof:");
    assert!(body_row("rcd-hidden-proof", &hides_proof).starts_with("FAIL body:"));
}

// (a) Mutant: a mid-line `<!--` that a later `-->` closes is stripped. Only a comment that opens
// a line hides anything, so `## Done` and what follows stay visible.
#[test]
fn a_mid_line_comment_opener_is_text() {
    let body =
        GOOD.replace("It works: a test.", "It works <!-- a test.") + "\n<!--\ntemplate\n-->\n";
    assert!(body_row("rcd-mid-line", &body).starts_with("PASS body:"));
}

// (b) Mutant: fences ignored when looking for comments. A bare `<!--` in a mermaid fence, with
// `A --> B` in it, stays text, so the trailing template comment is still the one that is ignored.
#[test]
fn a_comment_opener_in_a_fence_is_text() {
    let fence = "```mermaid\ngraph TD\nA --> B\n<!--\n```\n";
    let body =
        GOOD.replace("- A file.", &format!("- A file.\n\n{fence}")) + "\n<!--\ntemplate\n-->\n";
    assert!(body_row("rcd-fence", &body).starts_with("PASS body:"));
}

// (d) Mutant: any fence marker closes a fence. The four-backtick fence quoting a ``` line
// stays open until its own closer, so the `<!--` in it is text.
#[test]
fn a_fence_closes_only_on_a_run_as_long_as_its_own() {
    let fence = "````\n```\n<!--\n````\n";
    let body =
        GOOD.replace("- A file.", &format!("- A file.\n\n{fence}")) + "\n<!--\ntemplate\n-->\n";
    assert!(body_row("rcd-long-fence", &body).starts_with("PASS body:"));
}

// Each row is a block put after `- A file.` and a tail put after the Proof line. The body passes
// only when both read as the rule says. A tail comment that opens a line must be hidden, or the
// Proof line is not last. A block `<!--` that must stay text, with no `-->` after it, must not
// hide the Proof line.
#[test]
fn a_fence_and_an_indent_keep_a_comment_in_its_place() {
    const TAIL: &str = "\n<!--\ntemplate\n-->\n";
    let rows = [
        // Mutant: a fence closes on any long-enough run, with text after it (```js). The `<!--`
        // then opens a comment that hides the Proof line.
        ("```\n```js\n<!--\n```\n", TAIL, "run-with-text"),
        // Mutants: any mark closes a fence (the ``` line closes the ~~~ fence and the `<!--`
        // hides the Proof line), and `~` opens no fence (the ``` line opens one that never
        // closes, so the tail comment shows).
        ("~~~\n```\n<!--\n~~~\n", TAIL, "other-mark"),
        // Mutant: a run of 2 or more backticks opens a fence that never closes, so the tail
        // comment shows.
        ("``\n", TAIL, "two-backticks"),
        // Mutant: the indent guard is always true, so 4 spaces open a comment that hides the
        // Proof line.
        ("    <!-- code\n", TAIL, "four-space-comment"),
        // Mutant: the same guard, so 4 spaces open a fence that never closes and the tail
        // comment shows.
        ("    ```\n", TAIL, "four-space-fence"),
        // Mutant: the indent limit is under 3, so a 3-space comment after the Proof line shows
        // and the Proof line is not last.
        ("", "\n   <!--\ntemplate\n-->\n", "three-space-comment"),
    ];
    for (block, tail, name) in rows {
        let body = GOOD.replace("- A file.", &format!("- A file.\n\n{block}")) + tail;
        let row = body_row(&format!("rcd-table-{name}"), &body);
        assert!(row.starts_with("PASS body:"), "{name}: {row}");
    }
}

// (c) Mutant: the Size line read from the raw body. A `Size:` that opens a line inside a
// multi-line comment is hidden, so it does not count.
#[test]
fn a_size_line_inside_a_comment_does_not_count() {
    let tmp = sized("rcd-hidden-size", 400);
    let hidden = GOOD.replace("Closes #1", "<!--\nSize: nope\n-->\n\nCloses #1");
    let out = check(tmp.path(), &hidden, Some("feature"));
    assert!(size_row(&out).starts_with("FAIL size:"), "{}", out.text());
}

#[test]
fn takes_the_remote_ref_over_a_local_branch_named_like_it() {
    let tmp = sized("rcd-stray", 400);
    git(tmp.path(), &["branch", "origin/main", "feature"]);
    let out = check(tmp.path(), GOOD, Some("feature"));
    assert_eq!(
        size_row(&out),
        "FAIL size: 400 production lines over origin/main, fails at 800: from 400 the body needs a \"Size: <why it cannot split>\" line",
        "{}",
        out.text()
    );
}

/// A repo whose `origin/main` is the base and whose `feature` branch adds `lines` lines.
fn sized(name: &str, lines: usize) -> TempDir {
    let tmp = TempDir::new(name);
    let repo = tmp.path();
    git(repo, &["init", "-q", "-b", "main"]);
    write(&repo.join("README.md"), "base\n");
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", "base"]);
    let base = git_stdout(repo, &["rev-parse", "HEAD"]);
    git(repo, &["update-ref", "refs/remotes/origin/main", &base]);
    git(repo, &["checkout", "-q", "-b", "feature"]);
    write(&repo.join("src/a.ts"), &"x\n".repeat(lines));
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", "work"]);
    tmp
}

fn size_row(out: &Output) -> String {
    out.stdout
        .lines()
        .find(|line| line.contains(" size: "))
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn passes_a_small_branch() {
    let tmp = sized("rcd-small", 399);
    let out = check(tmp.path(), GOOD, Some("feature"));
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        size_row(&out),
        "PASS size: 399 production lines over origin/main, fails at 800: under 400"
    );
}

#[test]
fn fails_400_lines_without_a_size_line_and_passes_with_one() {
    let tmp = sized("rcd-400", 400);
    let out = check(tmp.path(), GOOD, Some("feature"));
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(
        size_row(&out),
        "FAIL size: 400 production lines over origin/main, fails at 800: from 400 the body needs a \"Size: <why it cannot split>\" line"
    );
    let noted = GOOD.replace(
        "Closes #1",
        "Size: one generated table, cannot split\n\nCloses #1",
    );
    let out = check(tmp.path(), &noted, Some("feature"));
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        size_row(&out),
        "PASS size: 400 production lines over origin/main, fails at 800: over 400, with the Size line"
    );
}

#[test]
fn fails_800_lines_even_with_a_size_line() {
    let tmp = sized("rcd-800", 800);
    let noted = GOOD.replace("Closes #1", "Size: cannot split\n\nCloses #1");
    let out = check(tmp.path(), &noted, Some("feature"));
    assert_eq!(out.code, 1, "{}", out.text());
    assert_eq!(
        size_row(&out),
        "FAIL size: 800 production lines over origin/main, fails at 800: over the cap, split the PR"
    );
}

#[test]
fn warns_instead_of_failing_a_branch_the_user_waived() {
    let tmp = sized("rcd-waived", 800);
    write(&tmp.path().join(".git/size-waiver"), "feature\n");
    let out = check(tmp.path(), GOOD, Some("feature"));
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        size_row(&out),
        "WARN size: 800 production lines over origin/main, fails at 800: over the cap, waived by the user"
    );
}

fn recorded_row(name: &str, project_env: &str, line: &str) -> String {
    let tmp = TempDir::new(name);
    write(&tmp.path().join(".claude/project.env"), project_env);
    let out = check(tmp.path(), &GOOD.replace("Closes #1", line), None);
    out.stdout
        .lines()
        .find(|line| line.contains(" body: "))
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn takes_a_closing_line_with_an_id_of_the_recorded_pattern() {
    let env = "TRACKER_ID_PATTERN='ENG-[0-9]+|OPS-[0-9]+'\n";
    for line in ["Closes ENG-12", "Part of OPS-1", "Refs ENG-3", "Closes #1"] {
        let row = recorded_row("rcd-pattern", env, line);
        assert!(row.starts_with("PASS body:"), "{line}: {row}");
    }
    for line in [
        "Closes XENG-12",
        "Closes ENG-12x",
        "Closes ENG-12.",
        "Closes ENG-12 and OPS-1",
        "Fixes ENG-12",
        "Closes SEC-1",
    ] {
        let row = recorded_row("rcd-mismatch", env, line);
        let want = format!("{NO_CLOSING} (an id that matches TRACKER_ID_PATTERN may replace #N)");
        assert_eq!(row, want, "{line}");
    }
}

#[test]
fn a_pattern_that_is_no_regex_passes_no_id_and_is_named() {
    for pattern in ["(", "a)|(b"] {
        let env = format!("TRACKER_ID_PATTERN='{pattern}'\n");
        let row = recorded_row("rcd-bad-pattern", &env, "Closes a");
        assert!(
            row.contains("TRACKER_ID_PATTERN is no regex"),
            "{pattern}: {row}"
        );
    }
}

#[test]
fn an_id_above_the_merge_danger_heading_is_no_closing_line() {
    let tmp = TempDir::new("rcd-id-above");
    write(
        &tmp.path().join(".claude/project.env"),
        "TRACKER_ID_PATTERN='ENG-[0-9]+'\n",
    );
    let body = GOOD
        .replace("Closes #1\n\n", "")
        .replace("## Done", "Closes ENG-12\n\n## Done");
    let out = check(tmp.path(), &body, None);
    assert!(out.stdout.contains(NO_CLOSING), "{}", out.stdout);
}

#[test]
fn the_pattern_is_read_from_the_main_checkout_not_the_worktree() {
    let tmp = TempDir::new("rcd-main-pattern");
    let main = tmp.path().canonicalize().expect("resolve the temp dir");
    git(&main, &["init", "-q"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
    git(&main, &["worktree", "add", "-q", "-b", "w", ".worktrees/w"]);
    let tree = main.join(".worktrees/w");
    let body = GOOD.replace("Closes #1", "Closes ENG-12");
    let env = "TRACKER_ID_PATTERN='ENG-[0-9]+'\n";
    write(&tree.join(".claude/project.env"), env);
    let own = check(&tree, &body, None);
    assert!(own.stdout.contains(NO_CLOSING), "{}", own.stdout);
    write(&main.join(".claude/project.env"), env);
    let recorded = check(&tree, &body, None);
    assert!(
        recorded.stdout.contains("PASS body:"),
        "{}",
        recorded.stdout
    );
}

#[test]
fn the_pattern_is_never_read_from_the_environment() {
    let tmp = TempDir::new("rcd-env-pattern");
    let file = tmp.path().join("pr.md");
    write(&file, &GOOD.replace("Closes #1", "Closes ENG-12"));
    let mut command = hook("ready-check");
    command
        .arg("--body-file")
        .arg(&file)
        .env("TRACKER_ID_PATTERN", "ENG-[0-9]+")
        .current_dir(tmp.path());
    let out = run(&mut command, "");
    assert!(out.stdout.contains(NO_CLOSING), "{}", out.stdout);
}

#[test]
fn counts_the_same_lines_as_the_ci_counter() {
    let tmp = sized("rcd-same", 450);
    let counted = run(
        hook("added-lines")
            .args(["origin/main", "feature"])
            .current_dir(tmp.path()),
        "",
    );
    assert_eq!(counted.stdout.lines().next(), Some("warn 450 800"));
    let out = check(tmp.path(), GOOD, Some("feature"));
    assert!(
        size_row(&out).contains("450 production lines"),
        "{}",
        out.stdout
    );
}
