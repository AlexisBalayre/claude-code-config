mod common;

use common::{executable, hook, path_with, run, wait_for_line, write, Output, TempDir, TmuxServer};
use serde_json::json;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const BINDINGS: &str = include_str!(concat!(env!("WORKER_TEMPLATES"), "/workers.tmux.conf"));

// Logs each call and keeps load-buffer's input. show-options prints the recorded pane %7, or
// for @worker_title the file `title`, capture-pane the screen the test wrote, and display-message the pane's MODE above that
// screen, or above `screen-<pane>` where the test drew one; the pane GONE names cannot be
// shown. list-windows prints the file `windows`, and attach-session records its $TMUX.
// paste-buffer redraws the screen as the file `after`, by default a box holding the buffer;
// with DRAWN=next the look after the paste still shows the old screen. The subcommand FAIL
// names exits 1, and the one HOLD names waits for the file `go`.
const TMUX: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE/tmux.log"
[ "$3" != "${HOLD:-}" ] || while [ ! -e "$FAKE/go" ]; do sleep 0.05; done
[ "$3" != "${FAIL:-}" ] || exit 1
case $3 in
  load-buffer) cat > "$FAKE/buf" ;;
  show-options) case $7 in
      @worker_title) cat "$FAKE/title" 2>/dev/null ;;
      *) [ -n "${NOPANE:-}" ] || echo %7 ;;
    esac ;;
  capture-pane) cat "$FAKE/screen" ;;
  display-message) [ "$6" != "${GONE:-none}" ] || exit 1
    echo "${MODE:-0}"; cat "$FAKE/screen-$6" 2>/dev/null || cat "$FAKE/screen"
    [ ! -e "$FAKE/next" ] || mv "$FAKE/next" "$FAKE/screen" ;;
  list-windows) cat "$FAKE/windows" ;;
  attach-session) echo "TMUX=${TMUX:-}" > "$FAKE/attached" ;;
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
            .env("HOME", self.tmp.path().join("home"))
            .env_remove("CLAUDE_CONFIG_DIR")
            // The tests may run inside a tmux pane.
            .env_remove("TMUX")
            .env("FAKE", self.tmp.path());
        command
    }

    /// Open the fake `workers` windows `@1`, `@2`, and so on, one a name, each recording the
    /// pane of its own number.
    fn windows(&self, names: &[&str]) {
        let rows: Vec<String> = (1..)
            .zip(names)
            .map(|(n, name)| format!("@{n} {n} 0 %{n} {name}\n"))
            .collect();
        write(&self.tmp.path().join("windows"), &rows.concat());
    }

    /// Record a live session of `name`, in `status` for `seconds` now.
    fn session(&self, name: &str, status: &str, seconds: u64) {
        session(&self.tmp.path().join("home"), name, status, seconds);
    }

    /// Draw a numbered dialog in the pane `pane` alone.
    fn dialog(&self, pane: &str) {
        write(
            &self.tmp.path().join(format!("screen-{pane}")),
            "Do you want to proceed?\n ❯ 1. Yes\n   2. No\n",
        );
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

fn ms_ago(seconds: u64) -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock past 1970");
    now.as_millis() as u64 - seconds * 1000
}

/// Write the session file `file` under `home`, as Claude Code keeps one.
fn record(home: &Path, file: &str, session: serde_json::Value) {
    write(
        &home.join(format!(".claude/sessions/{file}.json")),
        &session.to_string(),
    );
}

/// Record a session of `name` run by this test's own process, so it counts as live.
fn session(home: &Path, name: &str, status: &str, seconds: u64) {
    record(
        home,
        &name.replace('/', "_"),
        json!({
            "name": name,
            "pid": std::process::id(),
            "status": status,
            "statusUpdatedAt": ms_ago(seconds),
            "cwd": home.join("wt"),
        }),
    );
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
fn a_send_waits_for_a_state_directory_lock_and_sends_once_it_is_released() {
    let fixture = Fixture::new("lock-released");
    let held = std::fs::File::open(fixture.tmp.path()).expect("open the state directory");
    assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) }, 0);
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        drop(held);
    });
    let begun = Instant::now();
    let out = fixture.tmux(&["send", "w5-1", "hello"]);
    releaser.join().expect("the releasing thread");
    assert!(begun.elapsed() >= Duration::from_millis(900));
    assert_eq!((out.code, fixture.pasted()), (0, "hello".to_owned()));
}

#[test]
fn a_send_gives_up_on_a_state_directory_lock_still_held_after_the_wait() {
    let fixture = Fixture::new("lock-stuck");
    let work = fixture.tmp.path();
    let held = std::fs::File::open(work).expect("open the state directory");
    assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) }, 0);
    let mut command = fixture.command(&["send", "w5-1", "hello"]);
    let (done, finished) = std::sync::mpsc::channel();
    let begun = Instant::now();
    std::thread::spawn(move || done.send(run(&mut command, "")));
    // A send that waits for as long as the lock is held fails here, not by hanging.
    let out = finished
        .recv_timeout(Duration::from_secs(60))
        .expect("the send gives up on the lock");
    let took = begun.elapsed();
    assert!(took >= Duration::from_secs(10), "{took:?}");
    assert_eq!(out.code, 1, "{}", out.text());
    let named = format!("{} is still locked after 10 s", work.display());
    assert!(out.stderr.contains(&named), "{}", out.stderr);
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
        &["list", "w5-1"],
        &["jump"],
        &["jump", ""],
        &["jump", "w5", "w6"],
        &["menu", "a", "b"],
        &["next", "a", "b"],
        &["badge"],
        &["badge", "1"],
        &["badge", "@"],
        &["badge", "@1x"],
        &["badge", "w5-1"],
        &[],
    ] {
        let out = fixture.tmux(args);
        assert_eq!(out.code, 2, "args {args:?}: {}", out.text());
        assert!(fixture.log().is_empty(), "args {args:?} reached tmux");
    }
}

/// Own a real tmux server in a scratch state directory, where windows open as the launcher
/// opens them.
struct Real {
    // First, so the server is killed while its socket still exists.
    server: TmuxServer,
    tmp: TempDir,
}

impl Real {
    /// Start the server, or return None where tmux is not installed.
    fn start(test: &str) -> Option<Real> {
        let tmp = TempDir::new(test);
        let path = std::env::var_os("PATH").unwrap_or_default();
        let server = TmuxServer::start(&tmp.path().join("tmux.sock"), &path)?;
        Some(Real { server, tmp })
    }

    fn dir(&self) -> &Path {
        self.tmp.path()
    }

    /// Open a window running `script`, with the scratch directory as its `$0`, and record its
    /// pane the way the launcher does.
    fn open(&self, name: &str, script: &str) -> String {
        let dir = self.dir().display().to_string();
        let pane = self.server.tmux(&[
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
        self.server
            .tmux(&["set-option", "-w", "-t", &pane, "@worker_pane", &pane]);
        pane
    }

    fn tmux(&self, args: &[&str]) -> Output {
        run(
            hook("worker-tmux")
                .args(args)
                .current_dir(self.dir())
                .env("HOME", self.dir().join("home"))
                .env_remove("CLAUDE_CONFIG_DIR")
                .env_remove("TMUX")
                .env("AGENT_WORK", self.dir()),
            "",
        )
    }

    fn wait_for(&self, file: &str) -> String {
        wait_for_line(&self.dir().join(file))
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
    real.server.tmux(&["copy-mode", "-t", &pane]);
    let out = real.tmux(&["send", "w5-1", "hi"]);
    real.server
        .tmux(&["send-keys", "-t", &pane, "-X", "cancel"]);
    real.server.tmux(&["send-keys", "-t", &pane, "Enter"]);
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
    real.server
        .tmux(&["split-window", "-h", "-t", "=workers:=w5-2", "--", "cat"]);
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
    real.server.tmux(&[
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
    real.server.tmux(&["kill-pane", "-t", &pane]);
    let (sent, read) = (
        real.tmux(&["send", "w5-2", "hi"]),
        real.tmux(&["read", "w5-2"]),
    );
    std::thread::sleep(std::time::Duration::from_millis(300));
    let typed = std::fs::read_to_string(real.dir().join("got")).unwrap_or_default();
    assert_eq!((sent.code, read.code, typed), (1, 1, String::new()));
}

const RED: &str = "#[bg=colour203,fg=colour16,bold] waiting #[default]\n";
const YELLOW: &str = "#[bg=colour221,fg=colour16,bold] idle #[default]\n";
const GREEN: &str = "#[bg=colour114,fg=colour16,bold] working #[default]\n";
const GREY: &str = "#[bg=colour244,fg=colour16,bold] ? #[default]\n";

#[test]
fn badge_says_waiting_for_a_pane_showing_a_dialog_whatever_the_session_says() {
    for (test, screen) in [
        ("badge-options", " ❯ 1. Yes\n   2. No"),
        ("badge-footer", "Esc to cancel · Tab to amend"),
        // A dialog that draws its options between two rules of its own.
        ("badge-ruled", "────\n ❯ 1. Yes\n   2. No\n────"),
    ] {
        let fixture = Fixture::new(test);
        fixture.windows(&["w5-1"]);
        fixture.session("w5-1", "busy", 0);
        fixture.screen(screen, "");
        let out = fixture.tmux(&["badge", "@1"]);
        assert_eq!(out.stdout, RED, "screen {screen:?}");
    }
}

#[test]
fn badge_reads_idle_and_working_from_the_session_file() {
    for (status, badge) in [
        ("idle", YELLOW),
        ("busy", GREEN),
        ("shell", GREEN),
        ("compacting", GREY),
    ] {
        let fixture = Fixture::new(&format!("badge-{status}"));
        fixture.windows(&["w5-1"]);
        fixture.session("w5-1", status, 0);
        let out = fixture.tmux(&["badge", "@1"]);
        assert_eq!(out.stdout, badge, "status {status}");
    }
}

#[test]
fn badge_does_not_take_a_past_message_or_a_typed_draft_for_a_dialog() {
    let fixture = Fixture::new("badge-draft");
    fixture.windows(&["w5-1"]);
    fixture.session("w5-1", "idle", 0);
    fixture.screen(
        "❯ 1. Fix the test",
        "────\n❯ press Esc to cancel\n  ❯ 1. Yes\n────",
    );
    assert_eq!(fixture.tmux(&["badge", "@1"]).stdout, YELLOW);
}

#[test]
fn badge_prints_nothing_for_a_window_with_no_live_session() {
    // A pid whose process is gone: this one is reaped.
    let mut gone = Command::new("true").spawn().expect("true starts");
    let dead = gone.id();
    assert!(gone.wait().is_ok());
    for (test, window, hidden) in [
        ("no-session", "@1 1 0 %1 w5-2", "none"),
        ("no-pane", "@1 1 0  w5-1", "none"),
        ("no-window", "@2 2 0 %2 w5-1", "none"),
        ("pane-gone", "@1 1 0 %1 w5-1", "%1"),
        ("dead", "@1 1 0 %1 w5-9", "none"),
    ] {
        let fixture = Fixture::new(test);
        write(&fixture.tmp.path().join("windows"), &format!("{window}\n"));
        fixture.session("w5-1", "idle", 0);
        record(
            &fixture.tmp.path().join("home"),
            "dead",
            json!({"name": "w5-9", "pid": dead, "status": "idle"}),
        );
        let out = run(fixture.command(&["badge", "@1"]).env("GONE", hidden), "");
        assert_eq!((out.code, out.stdout.as_str()), (0, ""), "{test}");
    }
}

#[test]
fn badge_keeps_the_tree_line_on_the_window_and_clears_it_with_the_session() {
    let fixture = Fixture::new("badge-keep");
    fixture.windows(&["w5-1", "zsh"]);
    fixture.session("w5-1", "idle", 300);
    let kept: Vec<String> = ["@1", "@2"]
        .iter()
        .map(|window| {
            fixture.tmux(&["badge", window]);
            fixture.log().pop().unwrap_or_default()
        })
        .collect();
    assert_eq!(
        kept,
        [
            "set-option -wq -t @1 @worker_line #[bg=colour221,fg=colour16,bold] idle #[default] 5m  #[fg=colour180]PR ?#[default]  ",
            "set-option -wq -t @2 -u @worker_line",
        ]
    );
}

/// The tree line `badge` keeps for the worker w5-12, in `status` for 300 seconds, with the
/// window title `title` and the board's snapshot `prs`, taken that many seconds ago.
fn tree_line(
    test: &str,
    status: &str,
    title: &str,
    prs: Option<(u64, serde_json::Value)>,
) -> String {
    let fixture = Fixture::new(test);
    fixture.windows(&["w5-12"]);
    fixture.session("w5-12", status, 300);
    write(&fixture.tmp.path().join("title"), &format!("{title}\n"));
    if let Some((old, prs)) = prs {
        let at = ms_ago(old) / 1000;
        write(
            &fixture.tmp.path().join("logs/board-prs.json"),
            &json!({"at": at, "prs": prs}).to_string(),
        );
    }
    fixture.tmux(&["badge", "@1"]);
    let kept = "set-option -wq -t @1 @worker_line ";
    (fixture.log().iter())
        .find_map(|call| call.strip_prefix(kept))
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn the_tree_line_holds_each_state_in_its_own_colour() {
    for (status, pill) in [("idle", YELLOW), ("busy", GREEN), ("compacting", GREY)] {
        let line = tree_line(&format!("line-{status}"), status, "", None);
        assert!(line.starts_with(pill.trim_end()), "{status}: {line}");
    }
}

#[test]
fn the_tree_line_of_a_worker_showing_a_dialog_says_waiting_and_for_how_long() {
    let fixture = Fixture::new("line-waiting");
    fixture.windows(&["w5-12"]);
    fixture.session("w5-12", "busy", 300);
    fixture.screen(" ❯ 1. Yes\n   2. No", "");
    fixture.tmux(&["badge", "@1"]);
    let log = fixture.log().join("\n");
    let shown = format!("@worker_line {} 5m  ", RED.trim_end());
    assert!(log.contains(&shown), "{log}");
}

#[test]
fn the_tree_line_says_how_long_a_worker_has_been_idle_and_nothing_for_a_working_one() {
    let idle = tree_line("line-idle-age", "idle", "", None);
    assert!(idle.contains(" idle #[default] 5m  "), "{idle}");
    let busy = tree_line("line-busy-age", "busy", "", None);
    assert!(busy.contains(" working #[default]  #["), "{busy}");
    let compacting = tree_line("line-compacting-age", "compacting", "", None);
    assert!(!compacting.contains("5m"), "{compacting}");
}

#[test]
fn the_tree_line_ends_with_the_issue_title_kept_on_the_window() {
    let line = tree_line("line-title", "idle", "Show what a worker is on", None);
    assert!(line.ends_with("  Show what a worker is on"), "{line}");
}

#[test]
fn a_title_reaches_tmux_as_text_cut_to_60_characters() {
    let title = "#[bg=red]#(id) \u{1b}[2J;";
    let line = tree_line("line-escape", "idle", title, None);
    assert!(line.ends_with("  ##[bg=red]##(id) [2J"), "{line}");
    let long = "é".repeat(70);
    let line = tree_line("line-long", "idle", &long, None);
    assert!(line.ends_with(&format!("  {}", "é".repeat(60))), "{line}");
}

#[test]
fn a_title_loses_the_characters_that_hide_or_reorder_text() {
    for (name, mark) in [
        ("zwsp", '\u{200b}'),
        ("zwj", '\u{200d}'),
        ("rlo", '\u{202e}'),
        ("pdi", '\u{2069}'),
    ] {
        let line = tree_line(
            &format!("line-hidden-{name}"),
            "idle",
            &format!("a{mark}b"),
            None,
        );
        assert!(line.ends_with("  ab"), "{name}: {line}");
    }
}

// The cut comes first, then the `;` trim, then the doubling of `#`: a title that puts either
// mark on the 60th character tells the orders apart.
#[test]
fn a_title_is_cut_before_its_marks_are_trimmed_or_doubled() {
    let a = "a".repeat(59);
    let line = tree_line("line-cut-hash", "idle", &format!("{a}#tail"), None);
    assert!(line.ends_with(&format!("  {a}##")), "{line}");
    let line = tree_line("line-cut-semicolon", "idle", &format!("{a};;x"), None);
    assert!(line.ends_with(&format!("  {a}")), "{line}");
}

#[test]
fn the_tree_line_shows_the_issues_pr_and_its_state_in_that_states_colour() {
    for (state, colour) in [
        ("draft", 141),
        ("CI failed", 203),
        ("CI pending", 221),
        ("2 important", 208),
        ("ready", 114),
        ("open", 255),
        ("unknown", 180),
    ] {
        // The cursor row draws the line's colours over this background.
        let cursor = format!("mode-style \"bg=colour{colour},");
        assert!(
            !BINDINGS.contains(&cursor),
            "{state} hides under the cursor"
        );
        let prs =
            json!({"1": {"number": 7, "state": "ready"}, "12": {"number": 40, "state": state}});
        let line = tree_line(&format!("line-pr-{colour}"), "busy", "", Some((0, prs)));
        let shown = format!("  #[fg=colour{colour}]##40 {state}#[default]  ");
        assert!(line.contains(&shown), "{state}: {line}");
    }
}

#[test]
fn the_tree_line_says_no_pr_when_the_snapshot_holds_none_for_the_issue() {
    let prs = json!({"1": {"number": 7, "state": "ready"}});
    let line = tree_line("line-no-pr", "busy", "", Some((0, prs)));
    assert!(line.contains("#[fg=colour244]no PR#[default]"), "{line}");
}

#[test]
fn a_state_word_the_tree_does_not_list_is_drawn_as_unknown() {
    for (test, state) in [("word", "#(id)"), ("count", "#(id) important")] {
        let prs = json!({"12": {"number": 40, "state": state}});
        let line = tree_line(&format!("line-bad-{test}"), "busy", "", Some((0, prs)));
        assert!(
            line.contains("#[fg=colour180]##40 unknown#[default]") && !line.contains("#(id)"),
            "{line}"
        );
    }
}

#[test]
fn badge_builds_the_tree_line_without_calling_gh() {
    let fixture = Fixture::new("line-no-gh");
    fixture.windows(&["w5-12"]);
    fixture.session("w5-12", "idle", 300);
    executable(
        &fixture.tmp.path().join("bin/gh"),
        "#!/bin/sh\ntouch \"$FAKE/gh-ran\"\n",
    );
    let out = fixture.tmux(&["badge", "@1"]);
    let kept = fixture.log().join("\n");
    assert!(kept.contains("@worker_line "), "{kept} {}", out.stderr);
    assert!(!fixture.tmp.path().join("gh-ran").exists());
}

#[test]
fn the_tree_line_shows_the_age_of_a_snapshot_over_10_minutes_old() {
    for (old, shown) in [(590, "no PR#[default]"), (900, "no PR (15m old)#[default]")] {
        let prs = Some((old, json!({})));
        let line = tree_line(&format!("line-old-{old}"), "busy", "", prs);
        assert!(line.contains(shown), "{old}: {line}");
    }
    // A snapshot with no `at` reads as very old.
    let fixture = Fixture::new("line-no-at");
    fixture.windows(&["w5-12"]);
    fixture.session("w5-12", "busy", 300);
    write(
        &fixture.tmp.path().join("logs/board-prs.json"),
        r#"{"prs":{}}"#,
    );
    fixture.tmux(&["badge", "@1"]);
    let log = fixture.log().join("\n");
    assert!(log.contains("no PR (") && log.contains(" old)"), "{log}");
}

#[test]
fn list_prints_a_row_for_each_live_worker_window() {
    let fixture = Fixture::new("list");
    fixture.windows(&["zsh", "w5-1", "w5-2"]);
    fixture.session("w5-1", "idle", 300);
    fixture.session("w5-2", "busy", 7200);
    fixture.session("elsewhere-3", "busy", 0);
    let out = fixture.tmux(&["list"]);
    assert_eq!(
        out.stdout,
        "w5-1  idle  5m  2  ~/wt\nw5-2  working  2h  3  ~/wt\n"
    );
}

#[test]
fn the_latest_session_file_of_a_name_wins_and_updated_at_stands_in() {
    let fixture = Fixture::new("latest");
    fixture.windows(&["w5-1"]);
    let home = fixture.tmp.path().join("home");
    for (file, status, seconds) in [("old", "busy", 7200), ("new", "idle", 300)] {
        record(
            &home,
            file,
            json!({"name": "w5-1", "pid": std::process::id(), "status": status,
                "updatedAt": ms_ago(seconds), "cwd": "/elsewhere"}),
        );
    }
    let out = fixture.tmux(&["list"]);
    assert_eq!(out.stdout, "w5-1  idle  5m  1  /elsewhere\n");
}

#[test]
fn list_drops_control_characters_and_shortens_only_paths_under_home() {
    let fixture = Fixture::new("list-clean");
    fixture.windows(&["w5-1", "w5-2"]);
    let home = fixture.tmp.path().join("home");
    // A neighbour of home whose path starts with home's.
    let beside = format!("{}b/wt", home.display());
    for (name, cwd) in [("w5-1", "/a\u{1b}[2Jb"), ("w5-2", beside.as_str())] {
        record(
            &home,
            name,
            json!({"name": name, "pid": std::process::id(), "status": "idle",
                "statusUpdatedAt": ms_ago(300), "cwd": cwd}),
        );
    }
    let out = fixture.tmux(&["list"]);
    assert_eq!(
        out.stdout,
        format!("w5-1  idle  5m  1  /a[2Jb\nw5-2  idle  5m  2  {beside}\n")
    );
}

#[test]
fn sessions_are_read_from_claude_config_dir_when_it_is_set() {
    let fixture = Fixture::new("config-dir");
    fixture.windows(&["w5-1"]);
    let config = fixture.tmp.path().join("config");
    write(
        &config.join("sessions/1.json"),
        &json!({"name": "w5-1", "pid": std::process::id(), "status": "idle"}).to_string(),
    );
    let set = run(
        fixture
            .command(&["badge", "@1"])
            .env("CLAUDE_CONFIG_DIR", &config),
        "",
    );
    // An empty value is unset, which leaves `.claude` under HOME.
    fixture.session("w5-1", "busy", 0);
    let empty = run(
        fixture
            .command(&["badge", "@1"])
            .env("CLAUDE_CONFIG_DIR", ""),
        "",
    );
    assert_eq!(
        (set.stdout.as_str(), empty.stdout.as_str()),
        (YELLOW, GREEN)
    );
}

/// The calls that selected a window.
fn selected(fixture: &Fixture) -> Vec<String> {
    let log = fixture.log();
    log.into_iter()
        .filter(|call| call.starts_with("select-window"))
        .collect()
}

#[test]
fn next_picks_a_waiting_worker_over_one_idle_for_longer() {
    let fixture = Fixture::new("next-waiting");
    fixture.windows(&["w5-1", "w5-2", "w5-3"]);
    fixture.session("w5-1", "idle", 7200);
    fixture.session("w5-2", "busy", 0);
    fixture.session("w5-3", "busy", 0);
    fixture.dialog("%2");
    let out = fixture.tmux(&["next"]);
    assert_eq!(
        (out.code, selected(&fixture)),
        (0, vec!["select-window -t @2".to_owned()])
    );
}

#[test]
fn next_picks_the_longest_idle_worker() {
    let fixture = Fixture::new("next-idle");
    fixture.windows(&["w5-1", "w5-2", "w5-3"]);
    fixture.session("w5-1", "idle", 60);
    fixture.session("w5-2", "idle", 7200);
    fixture.session("w5-3", "busy", 90000);
    fixture.tmux(&["next"]);
    assert_eq!(selected(&fixture), ["select-window -t @2"]);
}

#[test]
fn next_leaves_the_current_window_for_another_waiting_or_idle_one() {
    for (test, other, picked) in [("next-away", "idle", "@2"), ("next-only", "busy", "@1")] {
        let fixture = Fixture::new(test);
        write(
            &fixture.tmp.path().join("windows"),
            "@1 1 1 %1 w5-1\n@2 2 0 %2 w5-2\n",
        );
        fixture.session("w5-1", "idle", 7200);
        fixture.session("w5-2", other, 60);
        fixture.tmux(&["next"]);
        assert_eq!(
            selected(&fixture),
            [format!("select-window -t {picked}")],
            "{test}"
        );
    }
}

#[test]
fn next_with_every_worker_busy_says_so_on_the_pressing_client() {
    let fixture = Fixture::new("next-busy");
    fixture.windows(&["w5-1"]);
    fixture.session("w5-1", "busy", 0);
    let out = fixture.tmux(&["next", "/dev/ttys001"]);
    let said = "display-message -c /dev/ttys001 worker-tmux: no worker is waiting or idle";
    assert_eq!(
        (
            out.code,
            out.stdout.as_str(),
            fixture.log().last().map(String::as_str)
        ),
        (0, "", Some(said))
    );
    assert!(selected(&fixture).is_empty());
}

#[test]
fn jump_selects_the_one_match_and_attaches_from_outside_the_workers_server() {
    for (test, tmux) in [("jump-shell", ""), ("jump-other", "/other,1,0")] {
        let fixture = Fixture::new(test);
        fixture.windows(&["w5-1", "x7-2"]);
        fixture.session("w5-1", "idle", 0);
        fixture.session("x7-2", "idle", 0);
        write(&fixture.tmp.path().join("tmux.sock"), "");
        let out = run(fixture.command(&["jump", "x7"]).env("TMUX", tmux), "");
        let log = fixture.log();
        let attached = std::fs::read_to_string(fixture.tmp.path().join("attached"));
        assert_eq!(
            (
                out.code,
                &log[log.len() - 2..],
                attached.unwrap_or_default()
            ),
            (
                0,
                &[
                    "select-window -t @2".to_owned(),
                    "attach-session -t =workers".to_owned()
                ][..],
                "TMUX=\n".to_owned()
            ),
            "{test}"
        );
    }
}

#[test]
fn jump_inside_the_workers_server_switches_the_client_instead_of_attaching() {
    let fixture = Fixture::new("jump-inside");
    fixture.windows(&["w5-1"]);
    fixture.session("w5-1", "idle", 0);
    let socket = fixture.tmp.path().join("tmux.sock");
    write(&socket, "");
    let out = run(
        fixture
            .command(&["jump", "w5"])
            .env("TMUX", format!("{},1,0", socket.display())),
        "",
    );
    assert_eq!(
        (out.code, fixture.log().last().map(String::as_str)),
        (0, Some("switch-client -t =workers"))
    );
}

#[test]
fn jump_prefers_an_exact_name_over_a_longer_one_it_prefixes() {
    let fixture = Fixture::new("jump-exact");
    fixture.windows(&["w5-120", "w5-12"]);
    fixture.session("w5-120", "idle", 0);
    fixture.session("w5-12", "idle", 0);
    let out = fixture.tmux(&["jump", "w5-12"]);
    assert_eq!(
        (out.code, selected(&fixture)),
        (0, vec!["select-window -t @2".to_owned()]),
        "{}",
        out.text()
    );
}

#[test]
fn jump_with_several_matches_or_none_exits_1_and_lists_them() {
    for (prefix, listed) in [("w5", [true, true, false]), ("q", [true, true, true])] {
        let fixture = Fixture::new(&format!("jump-{prefix}"));
        let names = ["w5-1", "w5-2", "x7-3"];
        fixture.windows(&names);
        for name in names {
            fixture.session(name, "idle", 0);
        }
        let out = fixture.tmux(&["jump", prefix]);
        let shown = names.map(|name| out.stderr.contains(name));
        assert_eq!((out.code, shown), (1, listed), "{}", out.stderr);
        assert!(selected(&fixture).is_empty(), "{prefix}");
    }
}

#[test]
fn menu_lists_each_worker_with_a_key_and_selects_its_window_by_id() {
    let fixture = Fixture::new("menu");
    fixture.windows(&["w5-1", "w5-2"]);
    fixture.session("w5-1", "idle", 300);
    fixture.session("w5-2", "busy", 7200);
    let out = fixture.tmux(&["menu", "/dev/ttys001"]);
    let menu = "display-menu -c /dev/ttys001 -T  workers  -x C -y C -- w5-1  idle  5m 1 select-window -t @1 w5-2  working  2h 2 select-window -t @2";
    assert_eq!(
        (out.code, fixture.log().last().map(String::as_str)),
        (0, Some(menu))
    );
}

#[test]
fn menu_keys_skip_j_and_run_out_after_z() {
    let fixture = Fixture::new("menu-keys");
    let names: Vec<String> = (1..=35).map(|n| format!("w5-{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    fixture.windows(&names);
    for name in &names {
        fixture.session(name, "idle", 300);
    }
    fixture.tmux(&["menu"]);
    let log = fixture.log();
    let menu = log.last().map(String::as_str).unwrap_or_default();
    for entry in [
        "w5-18  idle  5m i select-window -t @18",
        "w5-19  idle  5m k select-window -t @19",
        "w5-34  idle  5m z select-window -t @34",
        "w5-35  idle  5m  select-window -t @35",
    ] {
        assert!(menu.contains(entry), "{entry}: {menu}");
    }
}

#[test]
fn menu_with_no_worker_says_so() {
    let fixture = Fixture::new("menu-empty");
    fixture.windows(&["zsh"]);
    fixture.tmux(&["menu"]);
    assert_eq!(
        fixture.log().last().map(String::as_str),
        Some("display-message worker-tmux: no worker window")
    );
}

#[test]
fn a_name_or_status_that_holds_a_format_reaches_tmux_as_text() {
    let fixture = Fixture::new("inject");
    let made = fixture.tmp.path().join("x");
    let format = format!("#(touch {})", made.display());
    fixture.windows(&[&format]);
    fixture.session(&format, &format, 300);
    let badge = fixture.tmux(&["badge", "@1"]);
    fixture.tmux(&["menu"]);
    let log = fixture.log();
    let menu = log.last().map(String::as_str).unwrap_or_default();
    let label = format!("##(touch {})  ?  5m", made.display());
    assert_eq!(badge.stdout, GREY);
    assert!(menu.contains(&format!("-- {label} 1 ")), "{menu}");
    // A real server expands the label to the name itself, and runs nothing.
    let Some(real) = Real::start("inject-real") else {
        return;
    };
    let shown = real.server.tmux(&["display-message", "-p", &label]);
    // A `#(...)` job runs behind the command that expands it.
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!((shown, made.exists()), (format!("{format}  ?  5m"), false));
}

#[test]
fn a_real_server_badges_each_pane_and_next_selects_the_waiting_one() {
    let Some(real) = Real::start("real-badge") else {
        return;
    };
    let dialog = r#"printf ' ❯ 1. Yes\n   2. No\n'; echo up > "$0/dialog"; exec cat"#;
    real.open("w5-1", HUNDRED_LINES);
    real.open("w5-2", dialog);
    real.wait_for("ready");
    real.wait_for("dialog");
    // The pane may draw a moment after its script wrote the file.
    std::thread::sleep(std::time::Duration::from_millis(300));
    let home = real.dir().join("home");
    session(&home, "w5-1", "idle", 7200);
    session(&home, "w5-2", "busy", 0);
    let ids = real
        .server
        .tmux(&["list-windows", "-t", "=workers", "-F", "#{window_id}"]);
    // The server's own first window holds no worker.
    let badges: Vec<String> = ids
        .lines()
        .map(|id| real.tmux(&["badge", id]).stdout)
        .collect();
    let out = real.tmux(&["next"]);
    let current = real
        .server
        .tmux(&["display-message", "-p", "-t", "=workers:", "#W"]);
    assert_eq!(
        (badges, out.code, current),
        (
            vec![String::new(), YELLOW.to_owned(), RED.to_owned()],
            0,
            "w5-2".to_owned()
        ),
        "{}",
        out.text()
    );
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
    let windows = real
        .server
        .tmux(&["list-windows", "-t", "=workers", "-F", "#W"]);
    let windows: Vec<&str> = windows.lines().collect();
    assert_eq!(
        (windows.contains(&"w5-1"), windows.contains(&"w5-10")),
        (false, true)
    );
}
