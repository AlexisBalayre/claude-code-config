//! Run one headless `claude -p` job over the time since the last accepted run, and move that
//! window only when the output passes its checks. A scheduler such as cron calls it.

use crate::common::lock_within;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, DirBuilder, File};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage: claude-hooks scheduled-run --state <dir> --prompt <file> \
    --snapshot <program> --max-budget-usd <usd> [--check <program>] [--model <model>]";
const FLAGS: [&str; 6] = [
    "--state",
    "--prompt",
    "--snapshot",
    "--max-budget-usd",
    "--check",
    "--model",
];
// With --restricted and these tools, the model can change nothing: the harness writes the output.
const CLAUDE_ARGS: [&str; 10] = [
    "-p",
    "--strict-mcp-config",
    "--tools",
    "Read,Glob,Grep",
    "--no-session-persistence",
    "--restricted",
    "--permission-mode",
    "dontAsk",
    "--output-format",
    "json",
];

/// Why a run was refused, and what it printed.
struct Bad {
    why: String,
    text: String,
}

fn cannot_run(message: &str) -> ! {
    eprintln!("claude-hooks scheduled-run: {message}");
    exit(2)
}

fn or_stop<T>(result: std::io::Result<T>, path: &Path) -> T {
    result.unwrap_or_else(|error| cannot_run(&format!("{}: {error}", path.display())))
}

fn succeeds(command: &mut Command, what: &str) -> Result<(), String> {
    // The caller reads the output's path on stdout, so what the program prints goes to stderr.
    match command
        .stdin(Stdio::null())
        .stdout(std::io::stderr())
        .status()
    {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("the {what} failed ({status})")),
        Err(error) => Err(format!("the {what} did not start: {error}")),
    }
}

/// The result text of a `claude -p --output-format json` run that succeeded.
fn accept(exited_ok: bool, stdout: &[u8]) -> Result<String, Bad> {
    let raw = String::from_utf8_lossy(stdout);
    let printed: Value = serde_json::from_str(&raw).unwrap_or_default();
    let text = printed["result"]
        .as_str()
        .filter(|text| !text.trim().is_empty());
    let why = if !exited_ok {
        "claude exited with an error".to_owned()
    } else if printed["type"] != "result" {
        "claude printed no result".to_owned()
    } else if printed["is_error"] != false || printed["subtype"] != "success" {
        format!("claude reports a failed run ({})", printed["subtype"])
    } else if let Some(text) = text {
        return Ok(text.to_owned());
    } else {
        "the result is empty".to_owned()
    };
    let text = text.unwrap_or(&raw).to_owned();
    Err(Bad { why, text })
}

fn ask(claude: &mut Command, prompt: &str, since: u64, until: u64) -> Result<String, Bad> {
    let failed = |error: std::io::Error| Bad {
        why: format!("claude did not run: {error}"),
        text: String::new(),
    };
    let mut child = claude
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    if let Some(mut stdin) = child.stdin.take() {
        // A claude that exits before it reads its prompt fails the checks of its output.
        let _ = write!(
            stdin,
            "{prompt}\n\nThe window runs from {since} to {until}, in Unix seconds. \
             The inputs are the files in the current directory.\n"
        );
    }
    let out = child.wait_with_output().map_err(failed)?;
    accept(out.status.success(), &out.stdout)
}

/// Check `text`, publish it, then move the window to `until`.
fn publish(
    state: &Path,
    check: Option<&str>,
    text: String,
    since: u64,
    until: u64,
) -> Result<PathBuf, Bad> {
    let draft = state.join(format!("{since}-{until}.tmp"));
    or_stop(fs::write(&draft, &text), &draft);
    if let Some(check) = check {
        let mut check = Command::new(check);
        check
            .arg(&draft)
            .args([since.to_string(), until.to_string()]);
        if let Err(why) = succeeds(&mut check, "check") {
            let _ = fs::remove_file(&draft);
            return Err(Bad { why, text });
        }
    }
    // The window moves last, once the output is on disk under its name: a crash or a power loss
    // then repeats the window rather than skipping it.
    let synced = File::open(&draft).and_then(|file| file.sync_all());
    or_stop(synced, &draft);
    let output = state.join(format!("{since}-{until}.md"));
    or_stop(fs::rename(&draft, &output), &output);
    or_stop(File::open(state).and_then(|dir| dir.sync_all()), state);
    let next = state.join("window.tmp");
    let written = File::create(&next).and_then(|mut file| {
        writeln!(file, "{until}")?;
        file.sync_all()
    });
    or_stop(written, &next);
    let window = state.join("window");
    or_stop(fs::rename(&next, &window), &window);
    Ok(output)
}

pub fn run(args: &[String]) {
    let mut flags = HashMap::new();
    for pair in args.chunks(2) {
        match pair {
            [flag, value] if FLAGS.contains(&flag.as_str()) => {
                flags.insert(flag.as_str(), value.as_str())
            }
            _ => cannot_run(USAGE),
        };
    }
    let need = |flag| *flags.get(flag).unwrap_or_else(|| cannot_run(USAGE));
    let (snapshot, budget) = (need("--snapshot"), need("--max-budget-usd"));
    let prompt_file = Path::new(need("--prompt"));
    let prompt = or_stop(fs::read_to_string(prompt_file), prompt_file);

    let state = Path::new(need("--state"));
    or_stop(fs::create_dir_all(state), state);
    // Absolute, so the check gets a path that holds from any directory.
    let state = or_stop(state.canonicalize(), state);
    let lock_file = state.join("lock");
    let lock = or_stop(File::create(&lock_file), &lock_file);
    if !or_stop(lock_within(&lock, Duration::ZERO), &lock_file) {
        cannot_run("another run holds the lock")
    }
    let window = state.join("window");
    let since = match fs::read_to_string(&window) {
        Err(error) if error.kind() == ErrorKind::NotFound => 0,
        read => or_stop(read, &window)
            .trim()
            .parse::<u64>()
            .unwrap_or_else(|_| cannot_run(&format!("{}: not a time", window.display()))),
    };
    let until = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_secs());
    if until < since {
        cannot_run("the last window ends after now: check the clock")
    }

    // In the state directory: under cron the temp directory is often /tmp, where a sandboxed
    // session could swap the inputs. A killed run leaves them, and the lock says none uses them.
    let inputs = state.join("inputs");
    if inputs.symlink_metadata().is_ok() {
        or_stop(fs::remove_dir_all(&inputs), &inputs);
    }
    or_stop(DirBuilder::new().mode(0o700).create(&inputs), &inputs);
    let mut snapshot = Command::new(snapshot);
    snapshot
        .args([since.to_string(), until.to_string()])
        .arg(&inputs);
    let answer = succeeds(&mut snapshot, "snapshot")
        .map_err(|why| Bad {
            why,
            text: String::new(),
        })
        .and_then(|()| {
            let mut claude = Command::new("claude");
            claude
                .current_dir(&inputs)
                .args(CLAUDE_ARGS)
                .args(["--max-budget-usd", budget]);
            if let Some(model) = flags.get("--model") {
                claude.args(["--model", model]);
            }
            ask(&mut claude, &prompt, since, until)
        });
    let _ = fs::remove_dir_all(&inputs);

    let check = flags.get("--check").copied();
    match answer.and_then(|text| publish(&state, check, text, since, until)) {
        Ok(output) => println!("{}", output.display()),
        Err(Bad { why, text }) => {
            eprintln!("claude-hooks scheduled-run: {why}; the window stays at {since}");
            if !text.is_empty() {
                let rejected = state.join(format!("{until}.rejected"));
                or_stop(fs::write(&rejected, text), &rejected);
                eprintln!("its output is in {}", rejected.display());
            }
            exit(1)
        }
    }
}
