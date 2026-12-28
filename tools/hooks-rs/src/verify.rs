use crate::added_lines::git_loud;
use crate::check_agent_config::spawn_captured;
use crate::common::{git, git_command, main_pin, pin_repository, Config};
use crate::ensure_deps::{self, Mode};
use crate::lead_store;
use crate::pinned;
use crate::quality_checks::xargs;
use crate::sandbox;
use regex_lite::Regex;
use std::io::Write;
use std::os::unix::fs::FileExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, ExitStatus, Stdio};
use std::time::Duration;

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
    sandbox::trust_path();
    // Before the check below: it says what is wrong with a worktree's git files.
    if args.is_empty() {
        pin_repository("verify");
    }
    sandbox::refuse_planted();
    if !args.is_empty() {
        return lead_store::verify(args);
    }
    let top = git_loud(&["rev-parse", "--show-toplevel"]).unwrap_or_else(|code| exit(code));
    let Ok(exe) = std::env::current_exe() else {
        exit(1)
    };
    if std::env::set_current_dir(&top).is_err() {
        exit(1);
    }

    if !clean() {
        eprintln!("verify: commit or drop your changes first; a dirty tree is never stamped.");
        exit(1);
    }
    let git_dirs: Vec<PathBuf> = ["--git-dir", "--git-common-dir"]
        .iter()
        .filter_map(|flag| git(".", &["rev-parse", "--path-format=absolute", flag]))
        .map(PathBuf::from)
        .collect();
    let main = Config::main_checkout(Path::new("."));
    let config = commands(main.as_deref(), Path::new(&top));
    contain(&config, Path::new(&top), &git_dirs, main.as_deref(), true);
    if let Err(reason) = ensure_deps::ensure(&config, Mode::Gate) {
        eprintln!("verify: red: dependencies: {reason}");
        leave(1);
    }
    if !clean() {
        eprintln!("verify: INSTALL_CMD changed the tree; commit what it changed, or make it install without writing tracked files.");
        leave(1);
    }
    let head = git_loud(&["rev-parse", "HEAD"]).unwrap_or_else(|code| leave(code));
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
        git_loud(&["hash-object", "-t", "tree", "/dev/null"]).unwrap_or_else(|code| leave(code))
    });

    let git_dir = git_loud(&["rev-parse", "--git-dir"]).unwrap_or_else(|code| leave(code));
    let stamps = Path::new(&git_dir).join("verify-stamp");
    if let Err(code) = gates(&exe, &config, &base, &head, &stamps, false) {
        leave(code)
    }
    if let Err(code) = record(&stamps, &head) {
        leave(code)
    }
    sandbox::leave();
}

/// The profile whose commands `verify` runs: the main checkout's, else `top`'s. A missing one is
/// empty unless `refuse_hidden_commands` refuses it; one that cannot be read stops the run,
/// where `Config::load` would take it for empty.
pub fn commands(main: Option<&Path>, top: &Path) -> Config {
    if let Some(main) = main {
        refuse_hidden_commands(main);
    }
    let profile = main.unwrap_or(top).join(".claude/project.env");
    match std::fs::read_to_string(&profile) {
        Ok(text) => Config::parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Config::parse(""),
        Err(error) => {
            let profile = profile.display();
            eprintln!(
                "verify: red: cannot read {profile}: {error}. Make it a readable UTF-8 file."
            );
            exit(1)
        }
    }
}

/// Stop where the commands cannot be found: the main checkout's branch commits a profile that its
/// folder does not hold. git answers the parent of a git directory kept apart and named `.git`,
/// which is no checkout, for that directory's checkouts and their worktrees alike.
fn refuse_hidden_commands(main: &Path) {
    if main.join(".claude/project.env").is_file() {
        return;
    }
    let unread = |why: &str| -> ! {
        eprintln!(
            "verify: red: cannot check the commands of the main checkout {}: {why}.",
            main.display()
        );
        exit(1)
    };
    let pin = main_pin(main).unwrap_or_else(|reason| unread(&reason));
    // Held to that folder, and to what is on disk.
    let listed = pinned::git()
        .envs(pin)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["ls-tree", "--full-tree", "--name-only", "HEAD", "--"])
        .arg(".claude/project.env")
        .stderr(Stdio::null())
        .output();
    match listed {
        Ok(out) if out.status.success() && out.stdout.is_empty() => {}
        Ok(out) if out.status.success() => {
            eprintln!("verify: red: git names {} the main checkout, its branch commits .claude/project.env, and the folder holds none, so none of the commands would run. If that folder only keeps the git directory, move it to one not named .git (git init --separate-git-dir=<folder> in your checkout, then git worktree repair); else restore the file.", main.display());
            exit(1);
        }
        _ => unread("git cannot read what it has committed; restore .claude/project.env there, commit on its branch or fetch what git lacks"),
    }
}

/// Make the sandbox that the branch's code runs in, or stop and say why there is none.
pub fn contain(
    config: &Config,
    checkout: &Path,
    git_dirs: &[PathBuf],
    main: Option<&Path>,
    live: bool,
) {
    if let Err(reason) = sandbox::enter(config, checkout, git_dirs, main, live) {
        eprintln!("verify: red: cannot run the branch's code in a sandbox: {reason}. VERIFY_SANDBOX=\"off\" in the environment runs it with none.");
        exit(1);
    }
}

/// Exit, with the run's scratch folder deleted.
pub fn leave(code: i32) -> ! {
    // A step that failed may have moved a hidden file too.
    sandbox::check_moved();
    sandbox::leave();
    exit(code)
}

/// Whether the range from `base` to HEAD changed one of `paths`. A diff that fails counts as a
/// change.
fn changed(base: &str, paths: &[&str]) -> bool {
    !git_command()
        .args(["diff", "--quiet", base, "HEAD", "--"])
        .args(paths)
        .status()
        .is_ok_and(|status| status.success())
}

/// Run the gates on the checkout in the current directory, whose HEAD is `head`, for the range
/// from `base`; `stamps` holds the green trees seen so far. `lead_stamps` says `stamps` is the
/// lead's own file, which no worker can write: only then may a green tree in it let a docs-only
/// change skip the crate gates. Err holds the exit code of a run that stamps nothing.
pub fn gates(
    exe: &Path,
    config: &Config,
    base: &str,
    head: &str,
    stamps: &Path,
    lead_stamps: bool,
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
    // release build. A diff that fails counts as a change. A green ancestor in the lead's stamps
    // with only unread docs since also skips them (docs_only_since_stamp).
    let krate = "tools/hooks-rs";
    // What the tests read outside the crate: they run setup.sh, read the settings and the files
    // tracked under .claude/, .gitignore, the guards plugin, the marketplace, the shipped list,
    // the move-to-the-plugins page, the README's Quickstart, the Hooks, PR size, Quality,
    // Template release and Plugin tag workflows, and compile in files of plugins/guards/worker/
    // and the review package's kept-verdict line and summary comment. They also read
    // upstream-sync.sh and skeleton/. The Hooks workflow's Scope step adds the docs skeleton/
    // holds a twin of, which the tests read only there. `this_repository_passes` reads every
    // file of plugins/, the pages of plugins/guards/docs included, for the `AGENTS.md` sections
    // they name. Those pages are left out because `check-agent-config` makes that check on every
    // run.
    let read_by_crate = [
        krate,
        "setup.sh",
        "README.md",
        "plugins/guards",
        ":(exclude)plugins/guards/docs",
        ".claude-plugin/marketplace.json",
        ".claude-plugin/shipped.txt",
        ".gitignore",
        "docs/how-to/move-to-the-plugins.md",
        ".claude",
        ".github/workflows/hooks-rs.yml",
        ".github/workflows/plugin-tag.yml",
        ".github/workflows/pr-size.yml",
        ".github/workflows/quality.yml",
        ".github/workflows/template-release.yml",
        "tools/review/test/fixtures/kept-verdict.txt",
        "tools/review/test/fixtures/summary-comment.txt",
        "scripts/upstream-sync.sh",
        "skeleton",
    ];
    let untouched =
        !Path::new(krate).join("Cargo.toml").is_file() || !changed(base, &read_by_crate);
    let untouched = untouched || (lead_stamps && docs_only_since_stamp(stamps, head, krate));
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
    // The review tooling's own gates, the Review tooling job's three steps: no project.env key
    // could hold them, since a value there ships to adopters. Its tests read these files too, and
    // the review manifest, left out on purpose: they expect the shipped empty one.
    let read_by_tooling = [
        "tools/review",
        ".github/workflows/claude-code-review.yml",
        ".github/workflows/review-retro.yml",
        "docs/how-to/use-the-ci-review.md",
        "plugins/review/skills/pr-ci-review",
        "plugins/review/agents",
    ];
    if Path::new("tools/review/package.json").is_file() && changed(base, &read_by_tooling) {
        // Started there, not with `--dir`: Corepack reads the pinned pnpm from the starting folder,
        // and the run's empty HOME holds no default to fall back on.
        steps.extend(
            [
                "cd tools/review && pnpm install --frozen-lockfile",
                "cd tools/review && pnpm typecheck",
                "cd tools/review && pnpm test",
            ]
            .map(String::from),
        );
    }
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

/// The most `tee` keeps of the output: the tail, where a failure is named.
const KEPT: usize = 1 << 20;

/// Run `command` with its output, stdout and stderr merged, passed on as it comes, and return its
/// status and the tail of that output. The output goes through an unlinked file that is read at
/// its own offset, so a process the command leaves behind cannot hold this call open.
fn tee(command: &mut Command) -> std::io::Result<(ExitStatus, String)> {
    let (mut child, file) = spawn_captured(command)?;
    let (mut buf, mut kept, mut at) = ([0u8; 8192], Vec::new(), 0u64);
    let status = loop {
        let exited = child.try_wait()?;
        while let Ok(n @ 1..) = file.read_at(&mut buf, at) {
            // On stderr: the lock's own refusals were on stderr, and stdout stays the verdict's.
            let _ = std::io::stderr().write_all(&buf[..n]);
            kept.extend_from_slice(&buf[..n]);
            at += n as u64;
        }
        let excess = kept.len().saturating_sub(2 * KEPT);
        if excess > 0 {
            kept.drain(..excess + KEPT);
        }
        match exited {
            Some(status) => break status,
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let from = kept.len().saturating_sub(KEPT);
    Ok((status, String::from_utf8_lossy(&kept[from..]).into_owned()))
}

/// What step `place` printed, after its marker line: `output` holds every step's.
fn step_output<'a>(output: &'a str, nonce: &str, place: usize) -> &'a str {
    let marker = format!("# step {nonce} {place}: ");
    let from = output
        .rfind(&format!("\n{marker}"))
        .map(|at| at + 1)
        .or_else(|| output.starts_with(&marker).then_some(0));
    from.map_or(output, |from| {
        let rest = &output[from..];
        rest.split_once('\n').map_or("", |(_, after)| after)
    })
}

/// Run `steps` one after another under the gate lock and stop at the first red one: the last
/// stderr line is `verify: red: <step>`, with what names its failure after it.
pub fn run_steps(exe: &Path, steps: &[String]) -> Result<(), i32> {
    if steps.is_empty() {
        return Ok(());
    }
    // A red step exits 100 plus its place, so the lock's own failures and signals stay apart.
    // The markers carry a nonce, so a nested verify's own markers in a step's output are not read.
    let nonce = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos())
    );
    let script = r##"nonce=$1; shift; i=0; for step in "$@"; do i=$((i+1)); echo "# step $nonce $i: $step"; bash -c "$step" || exit $((100 + i)); done"##;
    let mut command = Command::new(exe);
    command
        .arg("gate-lock")
        .args(sandbox::wrap("bash"))
        .args(["-c", script, "_", &nonce])
        .args(steps)
        // With the marker, a suite may skip what a worker's sandbox refuses, and verify would then
        // stamp a tree whose tests did not all run.
        .env_remove("AGENT_WORKER");
    let (status, output) = tee(&mut command).map_err(|err| {
        eprintln!("verify: red: could not run the gates: {err}");
        1
    })?;
    // The last step has no next one to look for what it moved, and may have failed.
    sandbox::check_moved();
    if status.success() {
        // A test that needs a sandbox of its own cannot run inside this one, and passes.
        let skipped = output.lines().filter(|line| line.starts_with("SKIPPED "));
        let skipped = skipped.count();
        if skipped > 0 {
            println!("verify: {skipped} tests skipped themselves; see their SKIPPED lines.");
        }
        return Ok(());
    }
    let place = status
        .code()
        .and_then(|code| usize::try_from(code - 100).ok());
    let Some((place, step)) =
        place.and_then(|place| Some((place, steps.get(place.checked_sub(1)?)?)))
    else {
        return Err(status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
    };
    let detail = red_detail(step_output(&output, &nonce, place));
    eprintln!("verify: red: {step}{}", failing(&detail));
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
        return line.map_or(String::new(), shown);
    }
    let more = tests.len().saturating_sub(SHOWN);
    tests.truncate(SHOWN);
    if more > 0 {
        tests.push(format!("+{more} more"));
    }
    let names = [binaries.join(", "), tests.join(", ")];
    shown(
        &names
            .iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(": "),
    )
}

/// `text` as the verdict line may show it: no control character, which could redraw the line or
/// pass as another, and at most 160 characters.
fn shown(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(160).collect()
}

/// Whether a file may be one no gate reads: a `.md` file under `docs/`. The set stays this narrow
/// because the crate's tests read `plugins/`, `.claude/`, `setup.sh` and the top-level README of
/// this repository. A page of it that the crate's own files name is still read: see
/// `named_by_the_crate`.
fn unread_doc(file: &str) -> bool {
    file.strip_prefix("docs/")
        .is_some_and(|rest| rest.ends_with(".md"))
}

/// Every `.rs` file of the crate in the current checkout (`src`, `tests`, `build.rs`, below any
/// depth), joined; None when one cannot be read or is a link, so that the caller runs the gates.
fn crate_text(krate: &str) -> Option<String> {
    fn walk(dir: &Path, text: &mut String) -> Option<()> {
        for entry in std::fs::read_dir(dir).ok()? {
            let path = entry.ok()?.path();
            let kind = std::fs::symlink_metadata(&path).ok()?.file_type();
            if kind.is_symlink() {
                return None;
            }
            if kind.is_dir() {
                walk(&path, text)?;
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                text.push_str(&std::fs::read_to_string(&path).ok()?);
                text.push('\n');
            }
        }
        Some(())
    }
    let root = Path::new(krate);
    let mut text = std::fs::read_to_string(root.join("build.rs")).ok()?;
    for dir in ["src", "tests"] {
        walk(&root.join(dir), &mut text)?;
    }
    Some(text)
}

/// Whether the crate's files name a docs page by its path or by its file name (a test that opens
/// `docs/how-to/x.md` may name the directory in one constant and `x.md` in another). Such a page
/// is read by a gate, so a change to it runs them.
fn named_by_the_crate(text: &str, file: &str) -> bool {
    text.contains(file)
        || file
            .rsplit('/')
            .next()
            .is_some_and(|name| text.contains(name))
}

/// Whether the lead's stamps file holds a green tree of an ancestor of `head`, and only docs that
/// no file of the crate names differ since: then the crate gates cannot change. Any doubt says no.
fn docs_only_since_stamp(stamps: &Path, head: &str, krate: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(stamps) else {
        return false;
    };
    let Some(crate_files) = crate_text(krate) else {
        return false;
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
                .any(|name| !unread_doc(name) || named_by_the_crate(&crate_files, name))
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
    sandbox::check_moved();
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
    println!(
        "verify: tree {tree} of {head} is green. Sandbox: {}.",
        sandbox::name()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{changed, named_by_the_crate, red_detail, step_output, tee, unread_doc};
    use std::process::Command;

    #[test]
    fn the_unread_set_is_markdown_under_docs() {
        for file in ["docs/a.md", "docs/conventions/core.md"] {
            assert!(unread_doc(file), "{file}");
        }
        for file in [
            "README.md",
            "docs/a.txt",
            "docs/a.md.rs",
            "a/docs/a.md",
            "plugins/core/README.md",
            "plugins/guards/docs/README.md",
            "plugins/guards/worker/worker-prompt.md",
            "tools/hooks-rs/NOTES.md",
            "setup.sh",
        ] {
            assert!(!unread_doc(file), "{file}");
        }
    }

    #[test]
    fn a_page_the_crate_names_by_path_or_by_file_name_is_read() {
        let text = "const DIR: &str = \"docs/how-to/\";\nconst PAGE: &str = \"adopt.md\";";
        assert!(named_by_the_crate(text, "docs/how-to/adopt.md"));
        assert!(named_by_the_crate(text, "docs/other/adopt.md"));
        assert!(!named_by_the_crate(text, "docs/how-to/other.md"));
    }

    #[test]
    fn a_diff_that_fails_counts_as_a_change() {
        assert!(changed("no-such-base", &["src"]));
    }

    #[test]
    fn keeps_the_output_of_a_step_that_leaves_a_process_behind() {
        let mut command = Command::new("sh");
        command.args(["-c", "(sleep 60 &) ; echo out; echo err >&2; exit 3"]);
        let start = std::time::Instant::now();
        let (status, output) = tee(&mut command).expect("run the step");
        // A generous bound: a reader held open by the leftover sleep would wait the whole 60 s.
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
        assert_eq!(status.code(), Some(3));
        assert!(output.contains("out") && output.contains("err"), "{output}");
    }

    #[test]
    fn reads_only_the_red_step_s_output() {
        let output = "# step n 1: mypy .\nSuccess: no issues\n# step n 2: pytest\nFAILED x\n";
        assert_eq!(step_output(output, "n", 2), "FAILED x\n");
        assert_eq!(
            step_output(output, "n", 1),
            "Success: no issues\n# step n 2: pytest\nFAILED x\n"
        );
        assert_eq!(red_detail(step_output(output, "n", 2)), "FAILED x");
        assert_eq!(step_output("plain", "n", 3), "plain");
    }

    #[test]
    fn ignores_the_markers_of_a_nested_verify() {
        // The nested markers have the red step's place, one with a foreign nonce as a nested
        // verify prints, one without: neither may cut `a::b` off.
        let output = "# step n 3: cargo test\ntest a::b ... FAILED\n# step 99-1 3: nested\n\
                      # step 3: nested\ntest c::d ... FAILED\n\
                      error: test failed, to rerun pass `--test t`\n";
        let detail = red_detail(step_output(output, "n", 3));
        assert!(
            detail.contains("a::b") && detail.contains("c::d"),
            "{detail}"
        );
    }

    #[test]
    fn shows_no_control_character_and_at_most_160() {
        let output = format!("error: {}\r\u{1b}[31mred\n", "x".repeat(300));
        let shown = red_detail(&output);
        assert_eq!(shown.chars().count(), 160);
        assert!(!shown.contains('\r') && !shown.contains('\u{1b}'));
    }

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
