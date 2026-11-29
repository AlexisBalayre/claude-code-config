use crate::common::agent_work;
use crate::worker_permission::issue_of;
use regex_lite::Regex;
use std::io::Write;
use std::path::PathBuf;
use std::process::{exit, Command, Stdio};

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

    fn capture(&self, pane: &str, options: &[&str]) -> String {
        let captured = self
            .command()
            .args(["capture-pane", "-p"])
            .args(options)
            .args(["-t", pane])
            .stderr(Stdio::inherit())
            .output();
        match captured {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
            _ => exit(1),
        }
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
    let tmux = Tmux {
        socket: agent_work(".")
            .unwrap_or_else(|| {
                eprintln!("worker-tmux: no state directory: set AGENT_WORK");
                exit(2)
            })
            .join("tmux.sock"),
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

            let pane = tmux.claude_pane(name, &window);
            let screen = tmux.capture(&pane, &[]);
            let rows = rows(&screen);
            // On a dialog the paste reaches no text box and the Enter picks the highlighted
            // option. Claude Code draws each option as `❯ 1. Yes`, and a dialog's footer
            // holds `Esc to cancel`.
            let option = Regex::new(r"❯ [0-9]+\. ").unwrap_or_else(|_| exit(2));
            let dialog = rows[rows.len().saturating_sub(15)..]
                .iter()
                .any(|row| option.is_match(row) || row.contains("Esc to cancel"));
            // Any prompt box but one empty `❯ ` row between its two `─` rules is the user's
            // too (the mark is followed by a space or, since Claude Code 2.1.332, a no-break
            // space): bash mode would run the text as a ! line, and a draft would join it.
            // The last two rules are the live box's; earlier ones are scrollback.
            let rules: Vec<usize> = (0..rows.len())
                .filter(|&row| rows[row].starts_with('─'))
                .collect();
            let empty_box = matches!(rules[..], [.., top, bottom] if bottom == top + 2
                && rows[top + 1].strip_prefix('❯').is_some_and(|rest| rest.chars().all(|c| c == ' ' || c == '\u{a0}')));
            if dialog || !empty_box {
                eprintln!("worker-tmux: {name} shows a dialog, or a prompt box that is not empty in normal mode, which is the user's to answer; nothing sent");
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
            let sent = loaded
                && ran(tmux
                    .command()
                    .args(["paste-buffer", "-p", "-d", "-b", name, "-t", &pane]))
                && ran(tmux.command().args(["send-keys", "-t", &pane, "Enter"]));
            if !sent {
                exit(1)
            }
        }
        ("read", []) => {
            // -S -40 puts 40 lines of scrollback above the screen, so a short pane still
            // fills 40.
            let screen = tmux.capture(&tmux.claude_pane(name, &window), &["-J", "-S", "-40"]);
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
