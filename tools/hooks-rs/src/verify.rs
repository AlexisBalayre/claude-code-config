use crate::added_lines::git_loud;
use crate::common::{git, git_command, pin_repository, Config};
use crate::ensure_deps::{self, Mode};
use crate::lead_store;
use crate::quality_checks::xargs;
use regex_lite::Regex;
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{exit, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};

// An explicit mode, since status.showUntrackedFiles=no would hide a new file
// the gates read from disk but the commit lacks. Status stays out of nested repositories: a
// worker can add one to an index, the main checkout's too, and its config names commands.
fn clean() -> bool {
    let args = [
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=dirty",
    ];
    git(".", &args).unwrap_or_default().is_empty()
}

pub fn run(args: &[String]) {
    if !args.is_empty() {
        return lead_store::verify(args);
    }
    pin_repository("verify");
    let top = git_loud(&["rev-parse", "--show-toplevel"]).unwrap_or_else(|code| exit(code));
    let Ok(exe) = std::env::current_exe() else {
        exit(1)
    };
    if std::env::set_current_dir(&top).is_err() {
        exit(1);
    }
    let config = Config::load(".");

    if !clean() {
        eprintln!("verify: commit or drop your changes first; a dirty tree is never stamped.");
        exit(1);
    }
    if let Err(reason) = ensure_deps::ensure(&config, Mode::Gate) {
        eprintln!("verify: red: dependencies: {reason}");
        exit(1);
    }
    if !clean() {
        eprintln!("verify: INSTALL_CMD changed the tree; commit what it changed, or make it install without writing tracked files.");
        exit(1);
    }
    let head = git_loud(&["rev-parse", "HEAD"]).unwrap_or_else(|code| exit(code));
    // With no merge-base (the trunk was never fetched), diff from the empty tree, so every file counts
    // as changed. By its full name: a bare origin/<trunk> resolves to a branch or tag of that name first.
    let trunk = Some(config.get("GIT_TRUNK"))
        .filter(|trunk| !trunk.is_empty())
        .unwrap_or("main".into());
    let base = git(
        ".",
        &[
            "merge-base",
            &format!("refs/remotes/origin/{trunk}"),
            "HEAD",
        ],
    )
    .unwrap_or_else(|| {
        git_loud(&["hash-object", "-t", "tree", "/dev/null"]).unwrap_or_else(|code| exit(code))
    });

    let git_dir = git_loud(&["rev-parse", "--git-dir"]).unwrap_or_else(|code| exit(code));
    let stamps = Path::new(&git_dir).join("verify-stamp");
    if let Err(code) = gates(&exe, &config, &base, &head, &stamps) {
        exit(code)
    }
    if let Err(code) = record(&stamps, &head) {
        exit(code)
    }
}

/// Run the gates on the checkout in the current directory, whose HEAD is `head`, for the range
/// from `base`; `stamps` holds the green trees seen so far. Err holds the exit code of a run that
/// stamps nothing.
pub fn gates(
    exe: &Path,
    config: &Config,
    base: &str,
    head: &str,
    stamps: &Path,
) -> Result<(), i32> {
    let extensions: Vec<String> = config
        .get("SOURCE_EXTENSIONS")
        .split(' ')
        .filter(|e| !e.is_empty())
        .map(String::from)
        .collect();
    let sources: Vec<String> = Regex::new(&format!(r"\.({})$", extensions.join("|")))
        .ok()
        .filter(|_| !extensions.is_empty())
        .map(|source| {
            git(
                ".",
                &["diff", "--name-only", "--diff-filter=d", base, "HEAD"],
            )
            .unwrap_or_default()
            .lines()
            .filter(|file| source.is_match(file))
            .map(String::from)
            .collect()
        })
        .unwrap_or_default();

    // Lint and check-agent-config run before the lock: they need no machine to themselves, so a red
    // one never takes the lock. check-agent-config goes first, so the branch's lint cannot repoint
    // the worktree under it.
    let mut red = Vec::new();
    let mut lint_detail = String::new();
    let checked = Command::new(exe)
        .args(["check-agent-config", base, "HEAD"])
        .status();
    if !checked.is_ok_and(|status| status.success()) {
        red.push("check-agent-config");
    }
    // red is set before the print, so a print that fails (a closed pipe) cannot pass a red job.
    let lint_cmd = config.get("LINT_CMD");
    if !lint_cmd.is_empty() && !sources.is_empty() {
        let (green, output) = xargs(&lint_cmd, &sources);
        if !green {
            red.push("lint");
            lint_detail = red_detail(&String::from_utf8_lossy(&output));
            let _ = std::io::stderr().write_all(&output);
        } else if std::io::stdout().write_all(&output).is_err() {
            return Err(1);
        }
    }
    // The last stderr line names what failed, since the output above it can run to pages.
    if !red.is_empty() {
        eprintln!("verify: red: {}{}", red.join(", "), failing(&lint_detail));
        return Err(1);
    }

    // The hooks crate's own gates, only when the branch changed it, or a file its tests read, and
    // still holds it (its manifest: a deleted crate's ignored target/ survives): they cost a
    // release build. A diff that fails counts as a change. A stamped green ancestor with only
    // unread docs since also skips them (docs_only_since_stamp).
    let krate = "tools/hooks-rs";
    // What the tests read outside the crate: they run setup.sh, read the settings, the guards
    // plugin and the Hooks workflow and compile in files of .claude/worker/. That workflow's paths
    // list the same.
    let outside = [
        "setup.sh",
        "plugins/guards",
        ".claude/settings.json",
        ".claude/worker",
        ".github/workflows/hooks-rs.yml",
    ];
    let untouched = !Path::new(krate).join("Cargo.toml").is_file()
        || git_command()
            .args(["diff", "--quiet", base, "HEAD", "--", krate])
            .args(outside)
            .status()
            .is_ok_and(|status| status.success());
    let untouched = untouched || docs_only_since_stamp(stamps, head, krate, &outside);
    let mut steps: Vec<String> = if untouched {
        Vec::new()
    } else {
        [
            "cargo fmt --check",
            "cargo clippy --release --locked --all-targets -- -D warnings",
            "cargo test --release --locked",
        ]
        .iter()
        .map(|gate| format!("cd {krate} && {gate}"))
        .collect()
    };
    steps.extend(
        ["TYPECHECK_CMD", "TEST_CMD"]
            .iter()
            .map(|key| config.get(key))
            .filter(|step| !step.is_empty()),
    );
    run_steps(exe, &steps)?;

    if git(".", &["rev-parse", "HEAD"]).as_deref() != Some(head) || !clean() {
        eprintln!("verify: HEAD or the tree changed during the run, so the gates tested something else. Run .claude/bin/claude-hooks verify again.");
        return Err(1);
    }
    Ok(())
}

/// The longest output `tee` keeps: the tail, where a failure is named.
const KEPT: usize = 1 << 20;

/// Run `command` with its output passed on as it comes, and return the status and the last
/// `KEPT` bytes of both streams.
fn tee(command: &mut Command) -> std::io::Result<(ExitStatus, String)> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let kept = Arc::new(Mutex::new(Vec::new()));
    let pump = |mut from: Box<dyn Read + Send>, mut to: Box<dyn Write + Send>| {
        let kept = Arc::clone(&kept);
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n @ 1..) = from.read(&mut buf) {
                let _ = to.write_all(&buf[..n]).and_then(|()| to.flush());
                let mut kept = kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                kept.extend_from_slice(&buf[..n]);
                let excess = kept.len().saturating_sub(KEPT);
                kept.drain(..excess);
            }
        })
    };
    let out = child
        .stdout
        .take()
        .map(|out| pump(Box::new(out), Box::new(std::io::stdout())));
    let err = child
        .stderr
        .take()
        .map(|err| pump(Box::new(err), Box::new(std::io::stderr())));
    let status = child.wait()?;
    for thread in out.into_iter().chain(err) {
        let _ = thread.join();
    }
    let kept = kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    Ok((status, String::from_utf8_lossy(&kept).into_owned()))
}

/// Run `steps` one after another under the gate lock and stop at the first red one: the last
/// stderr line is `verify: red: <step>`, with what names its failure after it.
pub fn run_steps(exe: &Path, steps: &[String]) -> Result<(), i32> {
    if steps.is_empty() {
        return Ok(());
    }
    // A red step exits 100 plus its place, so the lock's own failures and signals stay apart.
    let script =
        r#"i=0; for step in "$@"; do i=$((i+1)); bash -c "$step" || exit $((100 + i)); done"#;
    let mut command = Command::new(exe);
    command
        .args(["gate-lock", "bash", "-c", script, "_"])
        .args(steps);
    let Ok((status, output)) = tee(&mut command) else {
        return Err(1);
    };
    if status.success() {
        return Ok(());
    }
    let step = status
        .code()
        .and_then(|code| usize::try_from(code - 101).ok())
        .and_then(|place| steps.get(place));
    let Some(step) = step else {
        return Err(status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
    };
    eprintln!("verify: red: {step}{}", failing(&red_detail(&output)));
    Err(1)
}

fn failing(detail: &str) -> String {
    if detail.is_empty() {
        String::new()
    } else {
        format!(" -- failing: {detail}")
    }
}

/// What names a red gate's failure in its `output`: the failing cargo test binaries and tests,
/// at most `SHOWN` of them, else its first error line, else its first line.
fn red_detail(output: &str) -> String {
    const SHOWN: usize = 3;
    let (mut binaries, mut tests) = (Vec::new(), Vec::new());
    for line in output.lines() {
        let line = line.trim_end();
        let name = line
            .strip_prefix("test ")
            .and_then(|rest| rest.strip_suffix(" ... FAILED"));
        let binary = line
            .split_once("to rerun pass `--")
            .and_then(|(_, rest)| rest.strip_suffix('`'))
            .map(|rest| rest.strip_prefix("test ").unwrap_or(rest));
        for (found, list) in [(name, &mut tests), (binary, &mut binaries)] {
            if let Some(found) = found.filter(|found| !list.iter().any(|seen| seen == found)) {
                list.push(found.to_owned());
            }
        }
    }
    if binaries.is_empty() && tests.is_empty() {
        let lines = || {
            output
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
        };
        let line = lines()
            .find(|line| line.starts_with("error") || line.starts_with("Diff in"))
            .or_else(|| lines().next());
        return line.map_or(String::new(), |line| line.chars().take(160).collect());
    }
    let more = tests.len().saturating_sub(SHOWN);
    tests.truncate(SHOWN);
    if more > 0 {
        tests.push(format!("+{more} more"));
    }
    [binaries.join(", "), tests.join(", ")]
        .iter()
        .filter(|part| !part.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(": ")
}

/// Whether the stamps file holds a green tree of an ancestor of `head`, and only `.md` files that
/// no crate gate reads differ since: then the crate gates cannot change. Any doubt says no.
fn docs_only_since_stamp(stamps: &Path, head: &str, krate: &str, outside: &[&str]) -> bool {
    let Ok(text) = std::fs::read_to_string(stamps) else {
        return false;
    };
    let read_by_a_gate = |file: &str| {
        let under = |dir: &str| {
            file.strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        !file.ends_with(".md")
            || under(krate)
            || outside.iter().any(|entry| file == *entry || under(entry))
    };
    for line in text.lines().rev() {
        let mut fields = line.split(' ');
        let (Some(tree), Some(_), Some(commit)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let stamped = git(".", &["rev-parse", &format!("{commit}^{{tree}}")]);
        let ancestor = git_command()
            .args(["merge-base", "--is-ancestor", commit, head])
            .status()
            .is_ok_and(|status| status.success());
        if stamped.as_deref() != Some(tree) || !ancestor {
            continue;
        }
        let diff = git(
            ".",
            &["diff", "--name-only", "-z", "--no-renames", commit, head],
        );
        // -z ends each name with a NUL, the last included, and the lead's verdict line is the last
        // one that starts with "verify: ", so this one does not.
        let read = |names: &str| {
            names
                .split('\0')
                .filter(|name| !name.is_empty())
                .any(read_by_a_gate)
        };
        if diff.is_some_and(|names| !read(&names)) {
            println!("crate gates skipped: only docs changed since green tree {tree}.");
            return true;
        }
    }
    false
}

/// Stamp the tree of `head` green in the file `stamps`.
pub fn record(stamps: &Path, head: &str) -> Result<(), i32> {
    let tree = git_loud(&["rev-parse", &format!("{head}^{{tree}}")])?;
    let date = Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .map(|out| out.stdout)
        .unwrap_or_default();
    let line = format!(
        "{tree} {} {head}\n",
        String::from_utf8_lossy(&date).trim_end()
    );
    let appended = std::fs::File::options()
        .append(true)
        .create(true)
        .open(stamps)
        .and_then(|mut file| file.write_all(line.as_bytes()));
    if let Err(err) = appended {
        eprintln!("verify: {}: {err}", stamps.display());
        return Err(1);
    }
    println!("verify: tree {tree} of {head} is green.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::red_detail;

    #[test]
    fn names_the_failing_binary_and_tests() {
        let output = "running 4 tests\ntest a::one ... FAILED\ntest b ... ok\ntest a::two ... FAILED\ntest c ... FAILED\ntest d ... FAILED\n\nfailures:\n    a::one\nerror: test failed, to rerun pass `--test lead_verify`\n";
        assert_eq!(
            red_detail(output),
            "lead_verify: a::one, a::two, c, +1 more"
        );
        assert_eq!(
            red_detail("error: test failed, to rerun pass `--lib`"),
            "lib"
        );
    }

    #[test]
    fn names_the_first_error_line_of_another_gate() {
        let clippy = "warning: unused\nerror: this `if` has the same block\n  --> src/a.rs:1";
        assert_eq!(red_detail(clippy), "error: this `if` has the same block");
        let fmt = "\nDiff in /x/src/a.rs:3:\n-a\n+b\n";
        assert_eq!(red_detail(fmt), "Diff in /x/src/a.rs:3:");
        assert_eq!(red_detail("\n  boom \nmore"), "boom");
        assert_eq!(red_detail(""), "");
    }
}
