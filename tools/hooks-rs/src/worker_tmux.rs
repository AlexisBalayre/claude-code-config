use crate::common::agent_work;
use crate::worker_permission::issue_of;
use regex_lite::Regex;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{exit, Command, Stdio};
use std::time::Duration;

const USAGE: &str = "usage: claude-hooks worker-tmux send <name> <text> | read <name> | stop <name>; <name> is <handle>-<N>, never lead";

fn usage() -> ! {
    eprintln!("{USAGE}");
    exit(2)
}

fn ran(command: &mut Command) -> bool {
    command.status().is_ok_and(|status| status.success())
}

/// The screen's rows without the blank ones under the last output.
// Claude Code draws inline, so a screen it has not filled ends in blank rows, and they would
// otherwise be the tail.
fn rows(screen: &str) -> Vec<&str> {
    let mut rows: Vec<&str> = screen.lines().collect();
    while rows.last().is_some_and(|row| row.trim().is_empty()) {
        rows.pop();
    }
    rows
}

struct Tmux {
    socket: PathBuf,
}

impl Tmux {
    fn command(&self) -> Command {
        let mut command = Command::new("tmux");
        command.arg("-S").arg(&self.socket);
        command
    }

    /// The pane the launcher kept in the window's @worker_pane, never the window's active one.
    // tmux never reuses a pane id, so once claude's pane is gone every call on it fails.
    fn claude_pane(&self, name: &str, window: &str) -> String {
        let shown = self
            .command()
            .args(["show-options", "-wqv", "-t", window, "@worker_pane"])
            .stderr(Stdio::inherit())
            .output();
        let pane = match shown {
            Ok(out) if out.status.success() => {
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            }
            _ => String::new(),
        };
        if pane.is_empty() {
            eprintln!("worker-tmux: no {name} window holding the pane the launcher recorded");
            exit(1)
        }
        pane
    }

    /// Return what a tmux call that must succeed printed.
    fn output(&self, args: &[&str]) -> String {
        match self.command().args(args).stderr(Stdio::inherit()).output() {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
            _ => exit(1),
        }
    }

    /// Return the text in claude's live prompt box without its whitespace, or None while a
    /// sender keeps out: the pane is in a tmux mode, shows a dialog, or draws no normal-mode
    /// box.
    fn prompt_box(&self, pane: &str) -> Option<String> {
        // In a tmux mode (copy mode, a scroll back) a paste still reaches claude and the Enter
        // does not. One call, so the mode is the one this screen was drawn in. -e keeps the
        // colours: the hint Claude Code draws dim in an empty box is no text.
        let shown = self.output(&[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_in_mode}",
            ";",
            "capture-pane",
            "-p",
            "-e",
            "-t",
            pane,
        ]);
        let (mode, screen) = shown.split_once('\n')?;
        let mut pieces = screen.split("\x1b[");
        let mut plain = pieces.next().unwrap_or_default().to_owned();
        let (mut lit, mut dim) = (plain.clone(), false);
        for piece in pieces {
            let (codes, text) = piece.split_once('m').unwrap_or((piece, ""));
            let mut codes = codes.split(';');
            while let Some(code) = codes.next() {
                match code {
                    "" | "0" | "22" => dim = false,
                    "2" => dim = true,
                    // An extended colour's own numbers, 5;N or 2;R;G;B, are no attribute.
                    "38" | "48" | "58" => {
                        let own = if codes.next() == Some("2") { 2 } else { 0 };
                        codes.nth(own);
                    }
                    _ => {}
                }
            }
            plain.push_str(text);
            lit.extend(text.chars().filter(|c| !dim || *c == '\n'));
        }

        // The live box is what the last two `─` rules hold; earlier ones are scrollback. Any
        // box but one whose first row starts with `❯` is the user's: bash mode would run the
        // text as a ! line.
        let lit: Vec<&str> = lit.lines().collect();
        let rules: Vec<usize> = (0..lit.len())
            .filter(|&row| lit[row].starts_with('─'))
            .collect();
        let [.., top, bottom] = rules[..] else {
            return None;
        };
        // On a dialog the paste reaches no text box and the Enter picks the highlighted
        // option. Claude Code indents an option, ` ❯ 1. Yes`, while a past message that
        // starts with a number is `❯ 1. ` from the row's start; a dialog's footer holds
        // `Esc to cancel`. The box's own rows are the sender's text once it is pasted.
        let rows = rows(&plain);
        let option = Regex::new(r"^\s+❯ [0-9]+\. ").unwrap_or_else(|_| exit(2));
        let dialog = (rows.len().saturating_sub(15)..rows.len())
            .filter(|row| !(top..=bottom).contains(row))
            .any(|row| option.is_match(rows[row]) || rows[row].contains("Esc to cancel"));
        let text: String = lit[top + 1..bottom].concat().split_whitespace().collect();
        text.strip_prefix('❯')
            .filter(|_| mode == "0" && !dialog)
            .map(str::to_owned)
    }
}

pub fn run(args: &[String]) {
    let (Some(verb), Some(name)) = (args.first(), args.get(1)) else {
        usage()
    };
    if issue_of(name).is_none() {
        usage()
    }
    // Exact matches: a bare name would also reach a window whose name only starts with it.
    let window = format!("=workers:={name}");
    let work = agent_work(".").unwrap_or_else(|| {
        eprintln!("worker-tmux: no state directory: set AGENT_WORK");
        exit(2)
    });
    let tmux = Tmux {
        socket: work.join("tmux.sock"),
    };
    match (verb.as_str(), &args[2..]) {
        ("send", [text]) => {
            // A first character the prompt box reads as a mode (a slash command, a ! shell
            // line, a # note, a & background task) is the user's own, in the worker's window.
            // Claude Code may trim leading whitespace, Unicode spaces included, so past the
            // ASCII ones the text must start with printable ASCII.
            let first = text.chars().find(|c| !" \t\n".contains(*c));
            if !first.is_some_and(|c| (' '..='~').contains(&c) && !"/!#&".contains(c)) {
                eprintln!("worker-tmux: send types no text that starts with /, !, # or &, or with anything but printable ASCII; the user runs those in the worker's window");
                exit(2)
            }
            // An ESC or a C1 CSI can end the bracketed paste early, and the rest would reach
            // the prompt as typed keys.
            if text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
            {
                eprintln!("worker-tmux: send types no control byte other than newline and tab");
                exit(2)
            }

            // Two sends at once would both find the box empty, and their pastes would join
            // into one message. The kernel drops the lock when this process ends, however it
            // ends.
            let state = File::open(&work).ok();
            #[allow(unsafe_code)]
            let locked = state
                .as_ref()
                .is_some_and(|dir| unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX) } == 0);
            if !locked {
                eprintln!("worker-tmux: cannot lock {}", work.display());
                exit(1)
            }

            let pane = tmux.claude_pane(name, &window);
            // A draft in the box would join the text.
            if tmux.prompt_box(&pane).as_deref() != Some("") {
                eprintln!("worker-tmux: {name} shows a dialog, a tmux mode, or a prompt box that is not empty in normal mode, which is the user's to answer; nothing sent");
                exit(1)
            }

            // One bracketed paste is one input event: typed keys wrap a long line and submit
            // it in parts.
            let loaded = tmux
                .command()
                .args(["load-buffer", "-b", name, "-"])
                .stdin(Stdio::piped())
                .spawn()
                .and_then(|mut child| {
                    child
                        .stdin
                        .take()
                        .map_or(Ok(()), |mut stdin| stdin.write_all(text.as_bytes()))?;
                    child.wait()
                })
                .is_ok_and(|status| status.success());
            if !(loaded
                && ran(tmux
                    .command()
                    .args(["paste-buffer", "-p", "-d", "-b", name, "-t", &pane])))
            {
                exit(1)
            }
            // The Enter is the key that does harm: on a dialog that opened since the first
            // look it picks the highlighted option, and after a key the user typed since, it
            // submits their draft too. Claude Code draws a paste within a frame, a long one
            // as a `[Pasted text #1 +4 lines]` mark; two seconds cover a busy machine.
            let pasted: String = text.split_whitespace().collect();
            let alone = (0..40).any(|_| {
                std::thread::sleep(Duration::from_millis(50));
                tmux.prompt_box(&pane).is_some_and(|shown| {
                    // The mark is the whole box: a second mark, or text after it, is the user's.
                    shown == pasted
                        || (shown.starts_with("[Pastedtext#")
                            && shown.find(']') == Some(shown.len() - 1))
                })
            });
            if !alone {
                eprintln!("worker-tmux: {name}'s prompt box does not show the pasted text alone (a dialog or a tmux mode opened, or the user typed); no Enter pressed, and the text may be left in the box");
                exit(1)
            }
            if !ran(tmux.command().args(["send-keys", "-t", &pane, "Enter"])) {
                exit(1)
            }
        }
        ("read", []) => {
            // -S -40 puts 40 lines of scrollback above the screen, so a short pane still
            // fills 40.
            let pane = tmux.claude_pane(name, &window);
            let screen = tmux.output(&["capture-pane", "-p", "-J", "-S", "-40", "-t", &pane]);
            let rows = rows(&screen);
            for row in &rows[rows.len().saturating_sub(40)..] {
                // The pane holds whatever the worker printed.
                let clean: String = row.chars().filter(|c| !c.is_control()).collect();
                println!("{clean}");
            }
        }
        ("stop", []) => {
            if !ran(tmux.command().args(["kill-window", "-t", &window])) {
                exit(1)
            }
        }
        _ => usage(),
    }
}
