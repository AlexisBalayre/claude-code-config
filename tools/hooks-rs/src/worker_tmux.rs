use crate::common::{agent_work, claude_dir, kill0, lock_within};
use crate::worker_permission::issue_of;
use crate::worker_tree;
use regex_lite::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage: claude-hooks worker-tmux send <name> <text> | read <name> | stop <name> | list | jump <prefix> | menu [client] | next [client] | badge <window id>; <name> is <handle>-<N>, never lead";

// The menu's keys, one a worker. `j` opens the menu, so it picks none.
const KEYS: &str = "123456789abcdefghiklmnopqrstuvwxyz";

// A send holds the lock for a few tmux calls and two seconds of waiting at most.
const SEND_WAIT: Duration = Duration::from_secs(10);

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

/// One look at claude's pane: the tmux mode it is in, and its screen as drawn and without the
/// text drawn dim.
struct Screen {
    mode: String,
    plain: String,
    lit: String,
}

impl Screen {
    /// The rows of the live prompt box's two rules: the last two `─` rows, as earlier ones are
    /// scrollback.
    fn rules(&self) -> Option<(usize, usize)> {
        let rules: Vec<usize> = (self.lit.lines().enumerate())
            .filter(|(_, line)| line.starts_with('─'))
            .map(|(row, _)| row)
            .collect();
        match rules[..] {
            [.., top, bottom] => Some((top, bottom)),
            _ => None,
        }
    }

    /// Whether the last rows show a dialog, which a key pressed in the pane would answer.
    // Claude Code indents an option, ` ❯ 1. Yes`, while a past message that starts with a
    // number is `❯ 1. ` from the row's start; a dialog's footer holds `Esc to cancel`. The
    // rows of a prompt box are the text typed into it. Rules around anything else are the
    // dialog's own, or old output.
    fn dialog(&self) -> bool {
        let boxed = self.rules().filter(|&(top, _)| {
            (self.lit.lines().nth(top + 1)).is_some_and(|row| row.starts_with('❯'))
        });
        let rows = rows(&self.plain);
        let option = Regex::new(r"^\s+❯ [0-9]+\. ").unwrap_or_else(|_| exit(2));
        (rows.len().saturating_sub(15)..rows.len())
            .filter(|row| !boxed.is_some_and(|(top, bottom)| (top..=bottom).contains(row)))
            .any(|row| option.is_match(rows[row]) || rows[row].contains("Esc to cancel"))
    }
}

/// What Claude Code records about a running session.
struct Session {
    status: String,
    /// When the session took that status, in ms since the epoch; the far future when unsaid.
    since: u64,
    cwd: String,
}

/// The live sessions of Claude Code's `sessions/<pid>.json` by name, the latest of each name.
fn sessions() -> HashMap<String, Session> {
    let mut live: HashMap<String, Session> = HashMap::new();
    let Ok(files) = std::fs::read_dir(claude_dir().join("sessions")) else {
        return live;
    };
    for path in files.flatten().map(|file| file.path()) {
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let Some(record) = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        else {
            continue;
        };
        let (Some(name), Some(pid)) = (record["name"].as_str(), record["pid"].as_u64()) else {
            continue;
        };
        // EPERM is a process this one may not signal, which runs all the same.
        if ![0, libc::EPERM].contains(&kill0(&pid.to_string())) {
            continue;
        }
        let text = |key: &str| record[key].as_str().unwrap_or_default().to_owned();
        let session = Session {
            status: text("status"),
            since: record["statusUpdatedAt"]
                .as_u64()
                .or_else(|| record["updatedAt"].as_u64())
                .unwrap_or(u64::MAX),
            cwd: text("cwd"),
        };
        // A pid the system reused keeps an old session's file alive beside the new one.
        if live.get(name).is_none_or(|kept| kept.since < session.since) {
            live.insert(name.to_owned(), session);
        }
    }
    live
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Waiting,
    Idle,
    Working,
    Unknown,
}

impl State {
    // Fixed words and colours: tmux expands what the badge and the menu print, so nothing a
    // session file says reaches it as it is.
    fn word(self) -> &'static str {
        match self {
            State::Waiting => "waiting",
            State::Idle => "idle",
            State::Working => "working",
            State::Unknown => "?",
        }
    }

    fn colour(self) -> &'static str {
        match self {
            State::Waiting => "colour203",
            State::Idle => "colour221",
            State::Working => "colour114",
            State::Unknown => "colour244",
        }
    }
}

/// A window of the `workers` session whose recorded pane runs a live session of its name.
struct Worker {
    window: String,
    index: String,
    name: String,
    state: State,
    since: u64,
    cwd: String,
    current: bool,
}

impl Worker {
    /// How long the session has been in its state, in its largest whole unit.
    fn age(&self) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        worker_tree::span(now.saturating_sub(self.since) / 1000)
    }

    /// The worker's line of `list`.
    fn row(&self) -> String {
        let home = std::env::var("HOME").unwrap_or_default();
        let cwd = match self.cwd.strip_prefix(&home) {
            Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
                format!("~{rest}")
            }
            _ => self.cwd.clone(),
        };
        let (state, age) = (self.state.word(), self.age());
        let row = format!("{}  {state}  {age}  {}  {cwd}", self.name, self.index);
        // The session file's text goes to a terminal.
        row.chars().filter(|c| !c.is_control()).collect()
    }
}

pub struct Tmux {
    pub socket: PathBuf,
}

impl Tmux {
    fn command(&self) -> Command {
        let mut command = Command::new("tmux");
        // Outside a UTF-8 locale, as a job of the server can run, tmux prints `_` for `❯`.
        command.env("LC_ALL", "C.UTF-8").arg("-S").arg(&self.socket);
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

    fn tree_line(&self, worker: &Worker) -> String {
        // A title that cannot be read costs the line only the title.
        let title = self
            .command()
            .args([
                "show-options",
                "-wqv",
                "-t",
                &worker.window,
                "@worker_title",
            ])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default();
        // A working worker's time in that state says nothing about a wait.
        let age = matches!(worker.state, State::Idle | State::Waiting).then(|| worker.age());
        worker_tree::line(
            self.socket.parent().unwrap_or(Path::new("")),
            (worker.state.colour(), worker.state.word(), age),
            issue_of(&worker.name).unwrap_or_default(),
            &title,
        )
    }

    /// Return what a tmux call printed, or None when it failed, its error on stderr.
    fn listed(&self, args: &[&str]) -> Option<String> {
        let out = self
            .command()
            .args(args)
            .stderr(Stdio::inherit())
            .output()
            .ok()
            .filter(|out| out.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// The names of the workers session's windows; None when tmux cannot list them.
    pub fn windows(&self) -> Option<Vec<String>> {
        let names = self.listed(&["list-windows", "-t", "=workers", "-F", "#W"])?;
        Some(names.lines().map(str::to_owned).collect())
    }

    /// How many workers run: the live panes that are their window's recorded @worker_pane. None
    /// when tmux cannot list them.
    // Not the session files `workers` reads: a claude just started may not have written its own
    // yet, and a launch counted late would pass the cap.
    pub fn running(&self) -> Option<usize> {
        let format = "#{pane_id} #{@worker_pane} #{pane_dead}";
        let panes = self.listed(&["list-panes", "-s", "-t", "=workers:", "-F", format])?;
        let running = panes
            .lines()
            .filter(|line| {
                let fields: Vec<&str> = line.split(' ').collect();
                matches!(fields[..], [pane, kept, "0"] if pane == kept)
            })
            .count();
        Some(running)
    }

    /// Look at claude's pane, or return None when tmux cannot show it.
    fn look(&self, pane: &str) -> Option<Screen> {
        // One call, so the mode is the one this screen was drawn in. -e keeps the colours: the
        // hint Claude Code draws dim in an empty box is no text.
        let out = self
            .command()
            .args(["display-message", "-p", "-t", pane, "#{pane_in_mode}", ";"])
            .args(["capture-pane", "-p", "-e", "-t", pane])
            .stderr(Stdio::inherit())
            .output()
            .ok()
            .filter(|out| out.status.success())?;
        let shown = String::from_utf8_lossy(&out.stdout);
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

        Some(Screen {
            mode: mode.to_owned(),
            plain,
            lit,
        })
    }

    /// Return the text in claude's live prompt box without its whitespace, or None while a
    /// sender keeps out: the pane is in a tmux mode, shows a dialog, or draws no normal-mode
    /// box.
    fn prompt_box(&self, pane: &str) -> Option<String> {
        let screen = self.look(pane).unwrap_or_else(|| exit(1));
        // Any box but one whose first row starts with `❯` is the user's: bash mode would run
        // the text as a ! line.
        let (top, bottom) = screen.rules()?;
        let lit: Vec<&str> = screen.lit.lines().collect();
        let text: String = lit[top + 1..bottom].concat().split_whitespace().collect();
        // In a tmux mode (copy mode, a scroll back) a paste still reaches claude and the Enter
        // does not. On a dialog the paste reaches no text box and the Enter picks the
        // highlighted option.
        text.strip_prefix('❯')
            .filter(|_| screen.mode == "0" && !screen.dialog())
            .map(str::to_owned)
    }

    /// The workers in window order, or only the one in the window `only`.
    fn workers(&self, only: Option<&str>) -> Vec<Worker> {
        let sessions = sessions();
        // Spaces, which no field before the name holds: outside UTF-8 tmux prints `_` for a tab.
        let listing = self.output(&[
            "list-windows",
            "-t",
            "=workers",
            "-F",
            "#{window_id} #{window_index} #{window_active} #{@worker_pane} #{window_name}",
        ]);
        listing
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(5, ' ');
                let (window, index) = (fields.next()?, fields.next()?);
                let current = fields.next()? == "1";
                let (pane, name) = (fields.next()?, fields.next()?);
                if pane.is_empty() || only.is_some_and(|only| only != window) {
                    return None;
                }
                let session = sessions.get(name)?;
                // The session file says busy while a dialog waits for the user.
                let state = if self.look(pane)?.dialog() {
                    State::Waiting
                } else {
                    match session.status.as_str() {
                        "busy" | "shell" => State::Working,
                        "idle" => State::Idle,
                        _ => State::Unknown,
                    }
                };
                Some(Worker {
                    window: window.to_owned(),
                    index: index.to_owned(),
                    name: name.to_owned(),
                    state,
                    since: session.since,
                    cwd: session.cwd.clone(),
                    current,
                })
            })
            .collect()
    }

    // By id: a name could read as another target.
    fn select(&self, worker: &Worker) {
        self.output(&["select-window", "-t", &worker.window]);
    }

    /// Show `text`, which tmux expands, on the status line of `client`, else of its own pick.
    fn message(&self, client: Option<&str>, text: &str) {
        let mut args = vec!["display-message"];
        if let Some(client) = client {
            args.extend(["-c", client]);
        }
        args.push(text);
        self.output(&args);
    }

    /// Select the worker named `prefix`, else the one whose name starts with it, and bring
    /// the user to it.
    fn jump(&self, prefix: &str) {
        let workers = self.workers(None);
        // A full name is never ambiguous, though `w5-12` also starts `w5-120`.
        let matching: Vec<&Worker> = match workers.iter().find(|worker| worker.name == prefix) {
            Some(named) => vec![named],
            None => (workers.iter())
                .filter(|worker| worker.name.starts_with(prefix))
                .collect(),
        };
        let [one] = matching[..] else {
            let (found, shown) = if matching.is_empty() {
                ("no worker window starts", workers.iter().collect())
            } else {
                ("several worker windows start", matching)
            };
            eprintln!("worker-tmux: {found} with '{prefix}'");
            for worker in shown {
                eprintln!("  {}", worker.row());
            }
            exit(1)
        };
        self.select(one);
        if !ran(&mut self.attach()) {
            exit(1)
        }
    }

    /// The call that brings the user to `workers`: a switch from inside its server, else an
    /// attach.
    pub fn attach(&self) -> Command {
        // $TMUX starts with the socket of the server this process runs under.
        let inside = std::env::var("TMUX").is_ok_and(|tmux| {
            let own = tmux.split(',').next().unwrap_or_default();
            matches!(
                (Path::new(own).canonicalize(), self.socket.canonicalize()),
                (Ok(own), Ok(workers)) if own == workers
            )
        });
        let verb = if inside {
            "switch-client"
        } else {
            "attach-session"
        };
        let mut command = self.command();
        command.args([verb, "-t", "=workers"]);
        // tmux refuses to attach from inside another server's pane while $TMUX is set.
        if !inside {
            command.env_remove("TMUX");
        }
        command
    }

    /// Open a menu of the workers on `client`, each entry selecting its window.
    fn menu(&self, client: Option<&str>) {
        let workers = self.workers(None);
        if workers.is_empty() {
            return self.message(client, "worker-tmux: no worker window");
        }
        let mut command = self.command();
        command.arg("display-menu");
        if let Some(client) = client {
            command.args(["-c", client]);
        }
        command.args(["-T", " workers ", "-x", "C", "-y", "C", "--"]);
        for (row, worker) in workers.iter().enumerate() {
            // Doubled, a `#` is text to tmux: a lone one starts a format, and `#(...)` runs a
            // shell command.
            let name = worker.name.replace('#', "##");
            command
                .arg(format!("{name}  {}  {}", worker.state.word(), worker.age()))
                .arg(KEYS.get(row..=row).unwrap_or_default())
                .arg(format!("select-window -t {}", worker.window));
        }
        if !ran(&mut command) {
            exit(1)
        }
    }

    /// Select the worker waiting the longest, else the one idle the longest, taking the
    /// current window only when no other is either.
    fn next(&self, client: Option<&str>) {
        let workers = self.workers(None);
        let pick = workers
            .iter()
            .filter(|worker| matches!(worker.state, State::Waiting | State::Idle))
            .min_by_key(|worker| (worker.current, worker.state != State::Waiting, worker.since));
        match pick {
            Some(worker) => self.select(worker),
            None => self.message(client, "worker-tmux: no worker is waiting or idle"),
        }
    }
}

pub fn run(args: &[String]) {
    let Some((verb, rest)) = args.split_first() else {
        usage()
    };
    let known = match (verb.as_str(), rest) {
        ("send", [name, _]) | ("read" | "stop", [name]) => issue_of(name).is_some(),
        ("list", []) | ("menu" | "next", [] | [_]) => true,
        ("jump", [prefix]) => !prefix.is_empty(),
        ("badge", [window]) => window
            .strip_prefix('@')
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())),
        _ => false,
    };
    if !known {
        usage()
    }
    // Exact matches: a bare name would also reach a window whose name only starts with it.
    let window = |name: &str| format!("=workers:={name}");
    let work = agent_work(".").unwrap_or_else(|| {
        eprintln!("worker-tmux: no state directory: set AGENT_WORK");
        exit(2)
    });
    let tmux = Tmux {
        socket: work.join("tmux.sock"),
    };
    match (verb.as_str(), rest) {
        ("send", [name, text]) => {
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
            let state = File::open(&work).and_then(|dir| {
                let locked = lock_within(&dir, SEND_WAIT)?;
                Ok((dir, locked))
            });
            match &state {
                Ok((_, true)) => {}
                Ok((_, false)) => {
                    eprintln!(
                        "worker-tmux: {} is still locked after {} s: another send, or another process, holds it; nothing sent",
                        work.display(),
                        SEND_WAIT.as_secs()
                    );
                    exit(1)
                }
                Err(error) => {
                    eprintln!("worker-tmux: cannot lock {}: {error}", work.display());
                    exit(1)
                }
            }

            let pane = tmux.claude_pane(name, &window(name));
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
        ("read", [name]) => {
            // -S -40 puts 40 lines of scrollback above the screen, so a short pane still
            // fills 40.
            let pane = tmux.claude_pane(name, &window(name));
            let screen = tmux.output(&["capture-pane", "-p", "-J", "-S", "-40", "-t", &pane]);
            let rows = rows(&screen);
            for row in &rows[rows.len().saturating_sub(40)..] {
                // The pane holds whatever the worker printed.
                let clean: String = row.chars().filter(|c| !c.is_control()).collect();
                println!("{clean}");
            }
        }
        ("stop", [name]) => {
            if !ran(tmux.command().args(["kill-window", "-t", &window(name)])) {
                exit(1)
            }
        }
        ("list", []) => {
            for worker in tmux.workers(None) {
                println!("{}", worker.row());
            }
        }
        ("jump", [prefix]) => tmux.jump(prefix),
        ("menu", client) => tmux.menu(client.first().map(String::as_str)),
        ("next", client) => tmux.next(client.first().map(String::as_str)),
        // The status line runs this for every window, so it prints nothing for one that holds
        // no worker.
        ("badge", [window]) => {
            let worker = tmux.workers(Some(window)).pop();
            // The `w` tree reads its line from the window: tmux does not redraw the tree when
            // a `#()` job of its own ends, so one there shows nothing, then the last opening's.
            let mut keep = tmux.command();
            keep.args(["set-option", "-wq", "-t", window]);
            match &worker {
                Some(worker) => keep.args(["@worker_line", &tmux.tree_line(worker)]),
                None => keep.args(["-u", "@worker_line"]),
            };
            ran(&mut keep);
            if let Some(worker) = worker {
                let (colour, word) = (worker.state.colour(), worker.state.word());
                // A filled pill: black on the state's colour.
                println!("#[bg={colour},fg=colour16,bold] {word} #[default]");
            }
        }
        _ => usage(),
    }
}
