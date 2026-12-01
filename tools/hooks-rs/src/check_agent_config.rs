use crate::added_lines::git_loud;
use crate::check_plugins;
use crate::common::pin_repository;
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::process::{exit, Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

const SETUP: &str = ".claude/skills/setup-agent-env";

/// Spawns `cmd` with stdout and stderr merged into one unlinked temp file, as `>file 2>&1` does,
/// so a background process the command leaves behind cannot hold the reader open.
pub fn spawn_captured(cmd: &mut Command) -> std::io::Result<(Child, File)> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!(
        "claude-hooks.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    );
    let path = std::env::temp_dir().join(name);
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    let _ = fs::remove_file(&path);
    let child = cmd
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file.try_clone()?)
        .spawn()?;
    Ok((child, file))
}

pub fn captured_output(mut file: File) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = file.rewind().and_then(|()| file.read_to_end(&mut out));
    out
}

fn is_word(byte: Option<&u8>) -> bool {
    byte.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// `grep -wF`: `name` somewhere in `text` with no word character on either side.
fn names_word(text: &[u8], name: &[u8]) -> bool {
    !name.is_empty()
        && text.windows(name.len()).enumerate().any(|(at, window)| {
            window == name
                && !(at > 0 && is_word(text.get(at - 1)))
                && !is_word(text.get(at + name.len()))
        })
}

/// The entries of `dir` whose name ends in `suffix`, dot files aside, in byte order.
fn names_in(dir: &str, suffix: &str) -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(suffix) && !name.starts_with('.'))
        .collect();
    found.sort();
    found
}

// A harness X.test.sh is affected when it changed, its subject (X.sh, or an extensionless X,
// beside it) changed, or it or a helper beside it (X.test.*) names a changed file's basename as a
// word. One read goes through no name: the lead-tools params reach their harnesses through lib.sh.
fn affects(harness: &str, changed: &[&str]) -> bool {
    let stem = harness.strip_suffix(".test.sh").unwrap_or(harness);
    let (dir, base) = stem.rsplit_once('/').unwrap_or((".", stem));
    let direct = changed.iter().any(|file| {
        *file == harness
            || *file == stem
            || file.strip_suffix(".sh") == Some(stem)
            || file.starts_with(&format!("{SETUP}/params/"))
    });
    direct
        || fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("{base}.test."))
                    && fs::read(entry.path()).is_ok_and(|text| {
                        changed.iter().any(|file| {
                            names_word(&text, file.rsplit('/').next().unwrap_or(file).as_bytes())
                        })
                    })
            })
}

/// Whether the frontmatter lists a path: a `- ` item between an opening `---` on line 1 and the
/// closing one.
fn lists_paths(doc: &str) -> bool {
    let mut lines = doc.lines();
    lines.next() == Some("---")
        && lines
            .take_while(|line| *line != "---")
            .filter_map(|line| line.trim_start().strip_prefix("- "))
            .any(|item| !item.trim_matches('"').is_empty())
}

/// How the conventions docs and their rules have drifted apart. A doc with `paths:` needs
/// `.claude/rules/<area>-conventions.md` as a symlink to it: without one, Claude Code never
/// injects the doc.
fn rules_drift() -> Vec<String> {
    let mut drift = Vec::new();
    for name in names_in("docs/conventions", ".md") {
        let area = name.trim_end_matches(".md");
        let doc = format!("docs/conventions/{name}");
        let rule = format!(".claude/rules/{area}-conventions.md");
        let target = format!("../../{doc}");
        if !fs::read(&doc).is_ok_and(|text| lists_paths(&String::from_utf8_lossy(&text))) {
            if fs::symlink_metadata(&rule).is_ok() {
                drift.push(format!("{doc} has no paths:, so {rule} must not exist"));
            }
        } else if !fs::read_link(&rule).is_ok_and(|link| link == Path::new(&target)) {
            drift.push(format!("{rule} must be a symlink to {target}"));
        }
    }
    for name in names_in(".claude/rules", "-conventions.md") {
        let area = name.trim_end_matches("-conventions.md");
        let doc = format!("docs/conventions/{area}.md");
        if !Path::new(&doc).is_file() {
            drift.push(format!(".claude/rules/{name} names no {doc}"));
        }
    }
    drift
}

pub fn run(args: &[String]) {
    let affected = args.first().is_some_and(|arg| arg == "--affected");
    let args = &args[affected as usize..];
    pin_repository("check-agent-config");
    let top = git_loud(&["rev-parse", "--show-toplevel"]).unwrap_or_else(|code| exit(code));
    if std::env::set_current_dir(&top).is_err() {
        exit(1);
    }
    let (Some(base), Some(head)) = (
        args.first().filter(|a| !a.is_empty()),
        args.get(1).filter(|a| !a.is_empty()),
    ) else {
        eprintln!(
            "check-agent-config: usage: claude-hooks check-agent-config [--affected] <base> <head>"
        );
        exit(1);
    };
    let diff = git_loud(&["diff", "--name-only", "--no-renames", base, head])
        .unwrap_or_else(|code| exit(code));
    let changed: Vec<&str> = diff.lines().collect();
    let (mut failures, mut lead_tools) = (0, false);

    for file in &changed {
        lead_tools |= file.starts_with(&format!("{SETUP}/lead-tools/"))
            || file.starts_with(&format!("{SETUP}/params/"));
        if file.ends_with(".sh")
            && Path::new(file).is_file()
            && !Command::new("bash")
                .args(["-n", file])
                .status()
                .is_ok_and(|status| status.success())
        {
            eprintln!("check-agent-config: bash -n failed on {file}");
            failures += 1;
        }
    }

    // On every run, whatever the range: it costs two directory reads.
    for drift in rules_drift() {
        eprintln!("check-agent-config: {drift}");
        failures += 1;
    }
    for problem in check_plugins::problems(base, head).unwrap_or_else(|code| exit(code)) {
        eprintln!("check-agent-config: {problem}");
        failures += 1;
    }

    let mut list = Vec::new();
    if lead_tools {
        let dir = format!("{SETUP}/lead-tools");
        list.extend(
            names_in(&dir, ".test.sh")
                .into_iter()
                .map(|name| format!("{dir}/{name}"))
                .filter(|path| Path::new(path).is_file()),
        );
    }
    if affected {
        list.retain(|harness| affects(harness, &changed));
    }

    // Longest first, by each harness's last time in this clone (an unknown one counts as longest), so
    // the longest never starts last behind three others. Results still print in list order.
    let times = format!(
        "{}/check-agent-config.times",
        git_loud(&["rev-parse", "--git-common-dir"]).unwrap_or_else(|code| exit(code))
    );
    let _ = fs::create_dir_all(&times);
    let time_file = |harness: &str| format!("{times}/{}", harness.replace('/', "_"));
    let mut order: Vec<(u64, String, usize)> = list
        .iter()
        .enumerate()
        .map(|(i, harness)| {
            let last = fs::read_to_string(time_file(harness))
                .ok()
                .and_then(|secs| secs.trim().parse().ok());
            (last.unwrap_or(999_999), i.to_string(), i)
        })
        .collect();
    order.sort();
    order.reverse();

    // Four at a time: run one by one, a lead-tools change takes many minutes. A caller under a held
    // gate lock must not pass its holder pid to the harnesses, whose gate-lock cases build and hold
    // their own. AGENT_REPO and AGENT_GH_REPO would point a lead-tools suite's scratch REPO at the
    // real one (lib.sh).
    let next = AtomicUsize::new(0);
    let results = Mutex::new(vec![None::<(bool, u64, Vec<u8>)>; list.len()]);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some((_, _, i)) = order.get(next.fetch_add(1, Ordering::SeqCst)) {
                    let start = Instant::now();
                    let mut cmd = Command::new("bash");
                    cmd.arg(&list[*i])
                        .env_remove("GATE_LOCK_HELD")
                        .env_remove("AGENT_REPO")
                        .env_remove("AGENT_GH_REPO");
                    let (passed, output) = match spawn_captured(&mut cmd) {
                        Ok((mut child, file)) => (
                            child.wait().is_ok_and(|status| status.success()),
                            captured_output(file),
                        ),
                        Err(err) => (false, format!("{err}\n").into_bytes()),
                    };
                    if let Ok(mut results) = results.lock() {
                        results[*i] = Some((passed, start.elapsed().as_secs(), output));
                    }
                }
            });
        }
    });

    for (harness, result) in list.iter().zip(results.into_inner().unwrap_or_default()) {
        let Some((passed, secs, output)) = result else {
            continue;
        };
        let _ = fs::write(time_file(harness), format!("{secs}\n"));
        if passed {
            println!("check-agent-config: {harness} passed ({secs}s)");
        } else {
            eprintln!("check-agent-config: {harness} failed ({secs}s):");
            let mut stderr = std::io::stderr().lock();
            for line in output.split_inclusive(|b| *b == b'\n') {
                let _ = stderr
                    .write_all(b"    ")
                    .and_then(|()| stderr.write_all(line));
            }
            if output.last().is_some_and(|b| *b != b'\n') {
                let _ = stderr.write_all(b"\n");
            }
            failures += 1;
        }
    }

    if failures > 0 {
        eprintln!("check-agent-config: {failures} failure(s)");
        exit(1);
    }
}
