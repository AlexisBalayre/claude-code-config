mod common;

use common::{executable, hook, path_with, run, write, Output, TempDir};
use std::path::{Path, PathBuf};
use std::process::Command;

// Logs each call and keeps load-buffer's input. show-options prints the recorded pane %7,
// capture-pane the screen the test wrote, and display-message the pane's MODE above that
// screen. paste-buffer redraws the screen as the file `after`, by default a box holding the
// buffer; with DRAWN=next the look after the paste still shows the old screen. The subcommand
// FAIL names exits 1, and the one HOLD names waits for the file `go`.
const TMUX: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE/tmux.log"
[ "$3" != "${HOLD:-}" ] || while [ ! -e "$FAKE/go" ]; do sleep 0.05; done
[ "$3" != "${FAIL:-}" ] || exit 1
case $3 in
  load-buffer) cat > "$FAKE/buf" ;;
  show-options) [ -n "${NOPANE:-}" ] || echo %7 ;;
  capture-pane) cat "$FAKE/screen" ;;
  display-message) echo "${MODE:-0}"; cat "$FAKE/screen"
    [ ! -e "$FAKE/next" ] || mv "$FAKE/next" "$FAKE/screen" ;;
  paste-buffer)
    [ -e "$FAKE/after" ] || printf '── w5-1 ─\n❯ %s\n────\n' "$(cat "$FAKE/buf")" > "$FAKE/after"
    cp "$FAKE/after" "$FAKE/${DRAWN:-screen}" ;;
esac
"#;

const EMPTY_BOX: &str = "────── w5-1 ─\n❯ \n────────\n  ~/wt · feature/x";
const LOOK: &str = "display-message -p -t %7 #{pane_in_mode} ; capture-pane -p -e -t %7";

struct Fixture {
    tmp: TempDir,
}

impl Fixture {
    /// Build a state directory with a fake tmux whose pane shows an empty prompt box.
    fn new(test: &str) -> Fixture {
        let fixture = Fixture {
            tmp: TempDir::new(test),
        };
        executable(&fixture.tmp.path().join("bin/tmux"), TMUX);
        fixture.screen("", EMPTY_BOX);
        fixture
    }

    /// Draw the pane: lines 1 to 100, a dialog, a prompt box, then the blank rows of a screen
    /// Claude Code has not filled, more of them than send's look at the last rows covers.
    fn screen(&self, dialog: &str, prompt_box: &str) {
        let mut rows: Vec<String> = (1..=100).map(|n| n.to_string()).collect();
        rows.extend(
            [dialog, prompt_box]
                .iter()
                .flat_map(|part| part.lines())
                .map(str::to_owned),
        );
        rows.extend(std::iter::repeat_n("  ".to_owned(), 20));
        write(
            &self.tmp.path().join("screen"),
            &format!("{}\n", rows.join("\n")),
        );
    }

    /// Set the screen the pane shows once the paste has landed: 100 lines, then `end`.
    fn after(&self, end: &str) {
        write(
            &self.tmp.path().join("after"),
            &format!("{}{end}\n", lines(1, 100)),
        );
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = hook("worker-tmux");
        command
            .args(args)
            .current_dir(self.tmp.path())
            .env("PATH", path_with(&[&self.tmp.path().join("bin")]))
            .env("AGENT_WORK", self.tmp.path())
            .env("FAKE", self.tmp.path());
        command
    }

    fn tmux(&self, args: &[&str]) -> Output {
        run(&mut self.command(args), "")
    }

    /// The fake's calls, without the `-S <socket>` each one starts with.
    fn log(&self) -> Vec<String> {
        let socket = format!("-S {}/tmux.sock ", self.tmp.path().display());
        let log = std::fs::read_to_string(self.tmp.path().join("tmux.log")).unwrap_or_default();
        log.lines()
            .map(|call| call.strip_prefix(&socket).unwrap_or(call).to_owned())
            .collect()
    }

    fn pasted(&self) -> String {
        std::fs::read_to_string(self.tmp.path().join("buf")).unwrap_or_default()
    }
}

fn lines(from: u32, to: u32) -> String {
    let numbers: Vec<String> = (from..=to).map(|n| n.to_string()).collect();
    format!("{}\n", numbers.join("\n"))
}

#[test]
fn send_is_one_bracketed_paste_then_enter_on_the_recorded_pane() {
    let fixture = Fixture::new("send");
    let out = fixture.tmux(&["send", "w5-1", "hello"]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        fixture.log(),
        [
            "show-options -wqv -t =workers:=w5-1 @worker_pane",
            LOOK,
            "load-buffer -b w5-1 -",
            "paste-buffer -p -d -b w5-1 -t %7",
            LOOK,
            "send-keys -t %7 Enter",
        ]
    );
}

#[test]
fn send_in_a_tmux_mode_sends_nothing() {
    let fixture = Fixture::new("mode");
    let out = run(
        fixture.command(&["send", "w5-1", "hello"]).env("MODE", "1"),
        "",
    );
    assert_eq!((out.code, &fixture.log()[1..]), (1, &[LOOK.to_owned()][..]));
}

#[test]
fn send_waits_for_claude_code_to_draw_the_paste() {
    let fixture = Fixture::new("drawn-late");
    let out = run(
        fixture
            .command(&["send", "w5-1", "hello"])
            .env("DRAWN", "next"),
        "",
    );
    assert_eq!(
        (out.code, &fixture.log()[4..]),
        (
            0,
            &[LOOK, LOOK, "send-keys -t %7 Enter"].map(str::to_owned)[..]
        )
    );
}

#[test]
fn a_paste_claude_code_folded_into_a_mark_is_submitted() {
    let fixture = Fixture::new("folded");
    fixture.after("── w5-1 ─\n❯\u{a0}[Pasted text #1 +4 lines]\n────");
    let out = fixture.tmux(&["send", "w5-1", "l1\nl2\nl3\nl4\nl5"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_paste_drawn_on_several_indented_rows_is_submitted() {
    let fixture = Fixture::new("wrapped");
    fixture.after("── w5-1 ─\n❯ a-first-word-th\n  at-wraps and more\n────");
    let out = fixture.tmux(&["send", "w5-1", "a-first-word-that-wraps and more"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_box_that_does_not_show_the_paste_alone_gets_no_enter() {
    for (test, after) in [
        (
            "since-dialog",
            "── w5-1 ─\n❯ hello\n────\n ❯ 1. Yes\n   2. No\n Esc to cancel",
        ),
        ("since-draft", "── w5-1 ─\n❯ drafthello\n────"),
        (
            "since-draft-folded",
            "── w5-1 ─\n❯ draft[Pasted text #1]\n────",
        ),
        ("since-other-text", "── w5-1 ─\n❯ hell\n────"),
        ("since-key-after", "── w5-1 ─\n❯ hellox\n────"),
        (
            "since-key-after-folded",
            "── w5-1 ─\n❯ [Pasted text #1 +4 lines]x\n────",
        ),
        ("since-other-brackets", "── w5-1 ─\n❯ [draft]\n────"),
        (
            "since-second-mark",
            "── w5-1 ─\n❯ [Pasted text #1 +4 lines][Pasted text #2 +9 lines]\n────",
        ),
        (
            "since-mark-then-brackets",
            "── w5-1 ─\n❯ [Pasted text #1 +4 lines]see [notes]\n────",
        ),
        ("since-nothing", EMPTY_BOX),
    ] {
        let fixture = Fixture::new(test);
        fixture.after(after);
        let out = fixture.tmux(&["send", "w5-1", "hello"]);
        let log = fixture.log();
        assert_eq!(
            (out.code, log.last().map(String::as_str)),
            (1, Some(LOOK)),
            "after {after:?}"
        );
        assert!(out.stderr.contains("no Enter pressed"), "{}", out.stderr);
    }
}

#[test]
fn a_paste_that_never_shows_is_looked_for_40_times() {
    let fixture = Fixture::new("looks");
    fixture.after(EMPTY_BOX);
    fixture.tmux(&["send", "w5-1", "hello"]);
    let looks = fixture.log().iter().filter(|call| *call == LOOK).count();
    assert_eq!(looks, 1 + 40);
}

#[test]
fn a_paste_that_never_shows_is_given_two_seconds() {
    let fixture = Fixture::new("deadline");
    fixture.after(EMPTY_BOX);
    let start = std::time::Instant::now();
    fixture.tmux(&["send", "w5-1", "hello"]);
    let waited = start.elapsed();
    assert!(
        waited >= std::time::Duration::from_millis(1900),
        "{waited:?}"
    );
}

#[test]
fn a_pasted_text_that_reads_like_a_dialog_is_submitted() {
    let fixture = Fixture::new("own-text");
    fixture.after("── w5-1 ─\n❯ press Esc to cancel, or pick\n  ❯ 1. Yes\n────");
    let out = fixture.tmux(&["send", "w5-1", "press Esc to cancel, or pick\n❯ 1. Yes"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn send_reaches_an_empty_box_under_a_past_message_that_starts_with_a_number() {
    let fixture = Fixture::new("past-message");
    fixture.screen("❯ 1. Fix the test\n  2. Push", EMPTY_BOX);
    let out = fixture.tmux(&["send", "w5-1", "hello"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_mode_the_pane_entered_after_the_paste_gets_no_enter() {
    let fixture = Fixture::new("since-mode");
    // The second look runs in the mode: the fake counts the looks in its log.
    executable(
        &fixture.tmp.path().join("bin/tmux"),
        &TMUX.replace(
            r#"echo "${MODE:-0}""#,
            r#"[ "$(grep -c display "$FAKE/tmux.log")" -lt 2 ]; echo $?"#,
        ),
    );
    let out = fixture.tmux(&["send", "w5-1", "hello"]);
    let log = fixture.log();
    assert_eq!((out.code, log.last().map(String::as_str)), (1, Some(LOOK)));
}

#[test]
fn a_second_send_waits_for_the_first_to_finish() {
    let fixture = Fixture::new("lock");
    let mut first = fixture.command(&["send", "w5-1", "one"]);
    let mut first = first
        .env("HOLD", "show-options")
        .spawn()
        .expect("the first send starts");
    while fixture.log().is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut second = fixture
        .command(&["send", "w5-1", "two"])
        .spawn()
        .expect("the second send starts");
    std::thread::sleep(std::time::Duration::from_millis(500));
    let held = fixture.log();
    write(&fixture.tmp.path().join("go"), "");
    assert!(first.wait().is_ok() && second.wait().is_ok());
    let log = fixture.log();
    let done = log.iter().position(|call| call.starts_with("send-keys"));
    let next = log
        .iter()
        .rposition(|call| call.starts_with("show-options"));
    assert_eq!(
        held.len(),
        1,
        "the second send ran under the first: {held:?}"
    );
    assert!(done.is_some() && done < next, "log {log:?}");
}

#[test]
fn send_reaches_a_box_whose_only_text_is_a_dim_hint() {
    for (test, dim) in [
        ("hint", "\u{1b}[2m"),
        ("hint-after-reset", "\u{1b}[0;2m"),
        ("hint-coloured", "\u{1b}[38;5;244;2m"),
        ("hint-true-colour", "\u{1b}[38;2;9;9;9;2m"),
    ] {
        let fixture = Fixture::new(test);
        fixture.screen(
            "",
            &format!(
                "\u{1b}[38;5;244m── w5-1 ─\n\u{1b}[39m❯ {dim}Try \"fix typecheck errors\"\u{1b}[0m\n\u{1b}[38;5;244m────"
            ),
        );
        let out = fixture.tmux(&["send", "w5-1", "hello"]);
        assert_eq!(out.code, 0, "dim {dim:?}: {}", out.text());
    }
}

#[test]
fn send_keeps_out_of_a_box_whose_text_is_not_dim() {
    for (test, draft) in [
        ("lit-colour-index-2", "\u{1b}[38;5;2mdraft"),
        ("lit-true-colour-2", "\u{1b}[38;2;2;2;2mdraft"),
        ("lit-background-2", "\u{1b}[48;2;2;2;2mdraft"),
        ("lit-underline-colour-2", "\u{1b}[58;5;2mdraft"),
        ("lit-after-22", "\u{1b}[2mhint\u{1b}[22mdraft"),
        ("lit-after-0", "\u{1b}[2mhint\u{1b}[0mdraft"),
        ("lit-after-empty", "\u{1b}[2mhint\u{1b}[mdraft"),
        ("lit-after-colour-reset", "\u{1b}[2mhint\u{1b}[39;0mdraft"),
        ("lit-bold", "\u{1b}[1mdraft"),
        ("lit-code-12", "\u{1b}[12mdraft"),
    ] {
        let fixture = Fixture::new(test);
        fixture.screen("", &format!("── w5-1 ─\n❯ {draft}\u{1b}[0m\n────"));
        let out = fixture.tmux(&["send", "w5-1", "hello"]);
        assert_eq!(
            (out.code, fixture.log().len()),
            (1, 2),
            "draft {draft:?}: {}",
            out.text()
        );
    }
}

#[test]
fn a_dialog_drawn_dim_or_in_colour_is_still_a_dialog() {
    for (test, dialog) in [
        ("dialog-dim", "\u{1b}[2mEsc to cancel\u{1b}[0m"),
        ("dialog-colour", " \u{1b}[36m❯\u{1b}[39m 1. Yes"),
    ] {
        let fixture = Fixture::new(test);
        fixture.screen(dialog, EMPTY_BOX);
        let out = fixture.tmux(&["send", "w5-1", "hello"]);
        assert_eq!((out.code, fixture.log().len()), (1, 2), "dialog {dialog:?}");
    }
}

#[test]
fn send_reaches_an_empty_box_under_a_row_whose_dim_text_ran_to_the_line_end() {
    let fixture = Fixture::new("dim-row-above");
    fixture.screen("out\u{1b}[2mput", &format!("\u{1b}[0m{EMPTY_BOX}"));
    let out = fixture.tmux(&["send", "w5-1", "hello"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn the_pasted_buffer_is_the_whole_text() {
    let fixture = Fixture::new("buffer");
    let brief = format!("{}Z", "x".repeat(999));
    fixture.tmux(&["send", "w5-1", &brief]);
    assert_eq!(fixture.pasted(), brief);
}

#[test]
fn send_takes_a_newline_and_a_tab() {
    let fixture = Fixture::new("newline");
    let text = "two lines,\n\tthe second indented";
    let out = fixture.tmux(&["send", "w5-1", text]);
    assert_eq!((out.code, fixture.pasted()), (0, text.to_owned()));
}

#[test]
fn send_takes_text_after_leading_spaces_tabs_and_newlines() {
    let fixture = Fixture::new("leading-blank");
    let text = "\n \thello";
    let out = fixture.tmux(&["send", "w5-1", text]);
    assert_eq!((out.code, fixture.pasted()), (0, text.to_owned()));
}

#[test]
fn send_stops_at_the_first_tmux_step_that_fails() {
    for step in ["load-buffer", "paste-buffer", "send-keys"] {
        let fixture = Fixture::new(&format!("fail-{step}"));
        let out = run(
            fixture
                .command(&["send", "w5-1", "hello"])
                .env("FAIL", step),
            "",
        );
        let log = fixture.log();
        let last = log.last().map(|call| call.split(' ').next());
        assert_eq!((out.code, last), (1, Some(Some(step))), "log {log:?}");
    }
}

#[test]
fn send_exits_1_when_the_look_fails() {
    let fixture = Fixture::new("fail-look");
    let out = run(
        fixture
            .command(&["send", "w5-1", "hello"])
            .env("FAIL", "display-message"),
        "",
    );
    assert_eq!((out.code, fixture.log().len()), (1, 2), "{}", out.text());
}

#[test]
fn send_exits_1_when_the_state_directory_cannot_be_locked() {
    let fixture = Fixture::new("no-dir");
    let gone = fixture.tmp.path().join("gone");
    let out = run(
        fixture
            .command(&["send", "w5-1", "hello"])
            .env("AGENT_WORK", &gone),
        "",
    );
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("cannot lock"), "{}", out.stderr);
    assert!(fixture.log().is_empty(), "{:?}", fixture.log());
}

#[test]
fn stop_exits_1_when_tmux_kills_no_window() {
    let fixture = Fixture::new("stop-fail");
    let out = run(
        fixture
            .command(&["stop", "w5-1"])
            .env("FAIL", "kill-window"),
        "",
    );
    assert_eq!(out.code, 1, "{}", out.text());
}

#[test]
fn with_no_state_directory_it_exits_2_without_calling_tmux() {
    let fixture = Fixture::new("no-state");
    let out = run(
        fixture.command(&["read", "w5-1"]).env_remove("AGENT_WORK"),
        "",
    );
    assert_eq!(out.code, 2, "{}", out.text());
    assert!(out.stderr.contains("set AGENT_WORK"), "{}", out.stderr);
    assert!(fixture.log().is_empty(), "{:?}", fixture.log());
}

#[test]
fn send_takes_non_ascii_text_after_an_ascii_first_character() {
    let fixture = Fixture::new("non-ascii");
    let out = fixture.tmux(&[
        "send",
        "w5-1",
        "Issue 1: caf\u{e9} \u{2713}, inside:\u{a0}ok",
    ]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn read_prints_the_last_40_lines_without_the_blank_rows_below() {
    let fixture = Fixture::new("read");
    fixture.screen("", "");
    let out = fixture.tmux(&["read", "w5-1"]);
    assert_eq!(out.stdout, lines(61, 100));
}

#[test]
fn read_on_a_pane_shorter_than_40_rows_prints_all_of_them() {
    let fixture = Fixture::new("read-short");
    write(&fixture.tmp.path().join("screen"), "a\nb\n  \n");
    let out = fixture.tmux(&["read", "w5-1"]);
    assert_eq!((out.code, out.stdout), (0, "a\nb\n".to_owned()));
}

#[test]
fn read_captures_the_recorded_pane_with_scrollback_and_wrapped_lines_joined() {
    let fixture = Fixture::new("read-calls");
    fixture.tmux(&["read", "w5-1"]);
    assert_eq!(
        fixture.log(),
        [
            "show-options -wqv -t =workers:=w5-1 @worker_pane",
            "capture-pane -p -J -S -40 -t %7",
        ]
    );
}

#[test]
fn read_drops_control_characters_the_worker_printed() {
    let fixture = Fixture::new("read-clean");
    fixture.screen("", "\u{1b}[2Jforged\u{9b}row\u{7}");
    let out = fixture.tmux(&["read", "w5-1"]);
    assert_eq!(out.stdout.lines().last(), Some("[2Jforgedrow"));
}

#[test]
fn stop_kills_the_window_by_its_exact_name() {
    let fixture = Fixture::new("stop");
    let out = fixture.tmux(&["stop", "w5-1"]);
    assert_eq!(
        (out.code, fixture.log()),
        (0, vec!["kill-window -t =workers:=w5-1".to_owned()])
    );
}

#[test]
fn send_on_a_dialog_reads_the_screen_and_sends_nothing() {
    for (test, dialog) in [
        (
            "dialog-options",
            "Do you want to proceed?\n ❯ 1. Yes\n   2. No",
        ),
        ("dialog-footer", "Esc to cancel · Tab to amend"),
    ] {
        let fixture = Fixture::new(test);
        fixture.screen(dialog, EMPTY_BOX);
        let out = fixture.tmux(&["send", "w5-1", "hello"]);
        assert_eq!(
            (out.code, &fixture.log()[1..]),
            (1, &[LOOK.to_owned()][..]),
            "dialog {dialog:?}"
        );
    }
}

#[test]
fn send_reaches_an_empty_box_when_a_dialog_option_scrolled_above_the_last_15_rows() {
    let fixture = Fixture::new("dialog-scrolled");
    fixture.screen(" ❯ 1. Yes", &format!("{}{EMPTY_BOX}", lines(1, 20)));
    let out = fixture.tmux(&["send", "w5-1", "hello"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn send_into_a_prompt_box_that_is_not_empty_in_normal_mode_sends_nothing() {
    let boxes = [
        ("box-bash", "── w5-1 ─\n! \n────\n  ! for shell mode"),
        (
            "box-bash-draft",
            "── w5-1 ─\n! pwd\n────\n  ! for shell mode",
        ),
        ("box-draft", "── w5-1 ─\n❯ fix the 1. item\n────"),
        (
            "box-two-lines",
            "── w5-1 ─\n❯ /help\n  second line of a draft\n────",
        ),
        (
            "box-empty-first",
            "── w5-1 ─\n❯ \n  a draft whose first line is empty\n────",
        ),
        (
            "box-stale",
            "── old ─\n❯ \n────\nsome output\n── w5-1 ─\n❯ /help\n────",
        ),
        ("box-none", ""),
    ];
    for (test, prompt_box) in boxes {
        let fixture = Fixture::new(test);
        fixture.screen("", prompt_box);
        let out = fixture.tmux(&["send", "w5-1", "hello"]);
        assert_eq!(
            (out.code, &fixture.log()[1..]),
            (1, &[LOOK.to_owned()][..]),
            "box {prompt_box:?}"
        );
    }
}

#[test]
fn send_reaches_a_live_empty_box_below_a_stale_draft_box() {
    let fixture = Fixture::new("live-box");
    fixture.screen(
        "",
        "── old ─\n❯ /help\n────\nsome output\n── w5-1 ─\n❯ \n────",
    );
    let out = fixture.tmux(&["send", "w5-1", "hello"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

// Claude Code 2.1.332 draws the empty box this way; a live launch showed the plain-space form
// alone refused every send.
#[test]
fn send_reaches_an_empty_box_whose_mark_is_followed_by_a_no_break_space() {
    let fixture = Fixture::new("nbsp-box");
    fixture.screen("", "── w5-1 ─\n❯\u{a0}\n────");
    let out = fixture.tmux(&["send", "w5-1", "hello"]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn send_refuses_a_command_a_shell_line_and_a_start_that_is_not_printable_ascii() {
    let fixture = Fixture::new("guard-start");
    for text in [
        "/handoff",
        "!ls",
        "#note",
        "&task",
        "  /handoff",
        "\n!ls",
        "\u{a0}/handoff",
        "\u{200b}/handoff",
        "\u{feff}!ls",
        "\u{85}/handoff",
        "\u{a0}hello",
        "\u{2003}hello",
        "\u{3000}hello",
        "",
        " \n\t",
    ] {
        let out = fixture.tmux(&["send", "w5-1", text]);
        assert_eq!(out.code, 2, "text {text:?}: {}", out.text());
        assert!(fixture.log().is_empty(), "text {text:?} reached tmux");
    }
}

#[test]
fn send_refuses_a_control_byte_other_than_newline_and_tab_and_says_so() {
    let fixture = Fixture::new("guard-control");
    for text in [
        "hi\u{1b}[201~/handoff",
        "one\rtwo",
        "hi\u{7f}x",
        "hi\u{80}x",
        "hi\u{85}there",
        "hi\u{9b}201~",
        "hi\u{9f}x",
    ] {
        let out = fixture.tmux(&["send", "w5-1", text]);
        assert_eq!(out.code, 2, "text {text:?}: {}", out.text());
        assert!(
            out.stderr.contains("no control byte"),
            "text {text:?}: {}",
            out.stderr
        );
        assert!(fixture.log().is_empty(), "text {text:?} reached tmux");
    }
}

#[test]
fn with_no_recorded_pane_send_and_read_stop_at_the_lookup() {
    for (test, args) in [
        ("nopane-send", &["send", "w5-1", "hi"][..]),
        ("nopane-read", &["read", "w5-1"]),
    ] {
        let fixture = Fixture::new(test);
        let out = run(fixture.command(args).env("NOPANE", "1"), "");
        assert_eq!(
            (out.code, fixture.log()),
            (
                1,
                vec!["show-options -wqv -t =workers:=w5-1 @worker_pane".to_owned()]
            ),
            "args {args:?}"
        );
    }
}

#[test]
fn a_bad_name_verb_or_argument_count_exits_2_without_calling_tmux() {
    let fixture = Fixture::new("usage");
    for args in [
        &["send", "lead", "hi"][..],
        &["read", "lead"],
        &["stop", "-x-1"],
        &["stop", "a.b-1"],
        &["stop", "a:b-1"],
        &["read", "w5"],
        &["send", "lead\nab-1", "hi"],
        &["send", "w5-1"],
        &["send", "w5-1", "a", "b"],
        &["read", "w5-1", "x"],
        &["kill", "w5-1"],
        &["stop"],
        &[],
    ] {
        let out = fixture.tmux(args);
        assert_eq!(out.code, 2, "args {args:?}: {}", out.text());
        assert!(fixture.log().is_empty(), "args {args:?} reached tmux");
    }
}

/// Own a real tmux server in a scratch state directory, with a detached `workers` session
/// where windows open as the launcher opens them, and kill it on drop.
struct Real {
    tmux: PathBuf,
    tmp: TempDir,
}

impl Real {
    /// Start the server, or return None where tmux is not installed.
    fn start(test: &str) -> Option<Real> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let Some(tmux) = std::env::split_paths(&path)
            .map(|dir| dir.join("tmux"))
            .find(|tmux| tmux.is_file())
        else {
            // A skip no log shows would leave these cases unrun on every CI runner.
            assert!(
                std::env::var_os("CI").is_none(),
                "tmux is not installed on this CI runner"
            );
            return None;
        };
        let real = Real {
            tmux,
            tmp: TempDir::new(test),
        };
        // macOS has no pipe2, so this spawn can inherit a pipe another test thread is opening.
        // The server would hold it for its whole life, and that thread's read would never end:
        // the shell closes every such descriptor before tmux starts. The shell is bash because
        // dash reads `exec 10>&-` as a command named 10.
        let close = r#"fd=3; while [ $fd -lt 256 ]; do eval "exec $fd>&-"; fd=$((fd + 1)); done; exec "$@""#;
        let started = run(
            Command::new("bash")
                .args(["-c", close, "bash"])
                .arg(&real.tmux)
                .arg("-S")
                .arg(real.dir().join("tmux.sock"))
                .args(["-f", "/dev/null", "new-session", "-d", "-s", "workers"])
                .args(["-x", "200", "-y", "50"]),
            "",
        );
        assert_eq!(started.code, 0, "tmux new-session: {}", started.stderr);
        Some(real)
    }

    fn dir(&self) -> &Path {
        self.tmp.path()
    }

    /// Run a tmux command on the server that must succeed, and return its stdout without the
    /// trailing newline.
    fn server(&self, args: &[&str]) -> String {
        let out = run(
            Command::new(&self.tmux)
                .arg("-S")
                .arg(self.dir().join("tmux.sock"))
                .args(args),
            "",
        );
        assert_eq!(out.code, 0, "tmux {args:?} failed: {}", out.stderr);
        out.stdout.trim_end_matches('\n').to_owned()
    }

    /// Open a window running `script`, with the scratch directory as its `$0`, and record its
    /// pane the way the launcher does.
    fn open(&self, name: &str, script: &str) -> String {
        let dir = self.dir().display().to_string();
        let pane = self.server(&[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            "=workers:",
            "-n",
            name,
            "--",
            "sh",
            "-c",
            script,
            &dir,
        ]);
        self.server(&["set-option", "-w", "-t", &pane, "@worker_pane", &pane]);
        pane
    }

    fn tmux(&self, args: &[&str]) -> Output {
        run(
            hook("worker-tmux")
                .args(args)
                .current_dir(self.dir())
                .env("AGENT_WORK", self.dir()),
            "",
        )
    }

    /// Wait up to five seconds for `file` in the scratch directory to hold a line, then return
    /// its text.
    fn wait_for(&self, file: &str) -> String {
        let path = self.dir().join(file);
        for _ in 0..50 {
            if std::fs::read_to_string(&path).is_ok_and(|text| text.contains('\n')) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        std::fs::read_to_string(&path).unwrap_or_default()
    }
}

// Before the scratch directory goes, so the socket still exists.
impl Drop for Real {
    fn drop(&mut self) {
        let _ = Command::new(&self.tmux)
            .arg("-S")
            .arg(self.dir().join("tmux.sock"))
            .arg("kill-server")
            .output();
    }
}

// An empty box 15 rows high with the cursor after its mark, so the terminal's echo of a long
// paste lands inside the box, where Claude Code draws it.
const BOX_THEN_CAT: &str = r#"printf '── w5-1 ─\n❯ \n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n────\n\033[16A\033[2C'; echo up > "$0/ready"; exec cat > "$0/got""#;
const HUNDRED_LINES: &str = r#"seq 100; echo up > "$0/ready"; exec cat"#;

#[test]
fn a_real_pane_receives_a_long_brief_as_one_line() {
    let Some(real) = Real::start("real-send") else {
        return;
    };
    real.open("w5-1", BOX_THEN_CAT);
    real.wait_for("ready");
    let brief = format!("{}Z", "x".repeat(999));
    let out = real.tmux(&["send", "w5-1", &brief]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(real.wait_for("got"), format!("{brief}\n"));
}

#[test]
fn a_real_pane_in_copy_mode_receives_nothing() {
    let Some(real) = Real::start("real-mode") else {
        return;
    };
    let pane = real.open("w5-1", BOX_THEN_CAT);
    real.wait_for("ready");
    real.server(&["copy-mode", "-t", &pane]);
    let out = real.tmux(&["send", "w5-1", "hi"]);
    real.server(&["send-keys", "-t", &pane, "-X", "cancel"]);
    real.server(&["send-keys", "-t", &pane, "Enter"]);
    assert_eq!((out.code, real.wait_for("got")), (1, "\n".to_owned()));
}

#[test]
fn a_real_pane_reads_back_its_last_40_lines() {
    let Some(real) = Real::start("real-read") else {
        return;
    };
    real.open("w5-2", HUNDRED_LINES);
    real.wait_for("ready");
    assert_eq!(real.tmux(&["read", "w5-2"]).stdout, lines(61, 100));
}

#[test]
fn read_on_a_split_real_window_prints_claudes_pane_not_the_active_one() {
    let Some(real) = Real::start("real-split") else {
        return;
    };
    real.open("w5-2", HUNDRED_LINES);
    real.wait_for("ready");
    // The user splits the window side by side: the new pane, their shell, is the active one.
    real.server(&["split-window", "-h", "-t", "=workers:=w5-2", "--", "cat"]);
    assert_eq!(real.tmux(&["read", "w5-2"]).stdout, lines(61, 100));
}

#[test]
fn once_claudes_real_pane_is_gone_send_and_read_fail_and_the_other_pane_gets_nothing() {
    let Some(real) = Real::start("real-gone") else {
        return;
    };
    let pane = real.open("w5-2", HUNDRED_LINES);
    real.wait_for("ready");
    // The other pane draws an empty box, so only the recorded pane keeps send out of it.
    let shell = BOX_THEN_CAT.replace("ready", "shell-ready");
    let dir = real.dir().display().to_string();
    real.server(&[
        "split-window",
        "-h",
        "-t",
        "=workers:=w5-2",
        "--",
        "sh",
        "-c",
        &shell,
        &dir,
    ]);
    real.wait_for("shell-ready");
    real.server(&["kill-pane", "-t", &pane]);
    let (sent, read) = (
        real.tmux(&["send", "w5-2", "hi"]),
        real.tmux(&["read", "w5-2"]),
    );
    std::thread::sleep(std::time::Duration::from_millis(300));
    let typed = std::fs::read_to_string(real.dir().join("got")).unwrap_or_default();
    assert_eq!((sent.code, read.code, typed), (1, 1, String::new()));
}

#[test]
fn stop_kills_the_real_window_and_leaves_the_others() {
    let Some(real) = Real::start("real-stop") else {
        return;
    };
    real.open("w5-1", "exec cat");
    real.open("w5-10", "exec cat");
    let out = real.tmux(&["stop", "w5-1"]);
    assert_eq!(out.code, 0, "{}", out.text());
    let windows = real.server(&["list-windows", "-t", "=workers", "-F", "#W"]);
    let windows: Vec<&str> = windows.lines().collect();
    assert_eq!(
        (windows.contains(&"w5-1"), windows.contains(&"w5-10")),
        (false, true)
    );
}
