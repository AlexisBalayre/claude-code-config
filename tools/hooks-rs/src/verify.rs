use crate::added_lines::git_loud;
use crate::common::{git, git_command, pin_repository, Config};
use crate::ensure_deps::{self, Mode};
use crate::lead_store;
use crate::quality_checks::xargs;
use regex_lite::Regex;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{exit, Command};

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
    if let Err(code) = gates(&exe, &config, &base, &head, &stamps, false) {
        exit(code)
    }
    if let Err(code) = record(&stamps, &head) {
        exit(code)
    }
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
            let _ = std::io::stderr().write_all(&output);
        } else if std::io::stdout().write_all(&output).is_err() {
            return Err(1);
        }
    }
    // The last stderr line names what failed, since the output above it can run to pages.
    if !red.is_empty() {
        eprintln!("verify: red: {}", red.join(", "));
        return Err(1);
    }

    // The hooks crate's own gates, only when the branch changed it, or a file its tests read, and
    // still holds it (its manifest: a deleted crate's ignored target/ survives): they cost a
    // release build. A diff that fails counts as a change. A green ancestor in the lead's stamps
    // with only unread docs since also skips them (docs_only_since_stamp).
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
    let untouched = untouched || (lead_stamps && docs_only_since_stamp(stamps, head));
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
    if !steps.is_empty() {
        let script = r#"for step in "$@"; do bash -c "$step" || { echo "verify: red: $step" >&2; exit 1; }; done"#;
        let status = Command::new(exe)
            .args(["gate-lock", "bash", "-c", script, "_"])
            .args(&steps)
            .status();
        match status {
            Ok(status) if status.success() => {}
            Ok(status) => {
                return Err(status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
            }
            Err(_) => return Err(1),
        }
    }

    if git(".", &["rev-parse", "HEAD"]).as_deref() != Some(head) || !clean() {
        eprintln!("verify: HEAD or the tree changed during the run, so the gates tested something else. Run .claude/bin/claude-hooks verify again.");
        return Err(1);
    }
    Ok(())
}

/// Whether no gate reads a file: the top-level README, or a `.md` file under `docs/`. The set stays
/// this narrow because the crate's tests read `plugins/`, `.claude/` and `setup.sh` of this
/// repository; `tests/verify.rs` fails when a source or test of the crate names a path in it.
pub fn unread_doc(file: &str) -> bool {
    file == "README.md"
        || file
            .strip_prefix("docs/")
            .is_some_and(|rest| rest.ends_with(".md"))
}

/// Whether the lead's stamps file holds a green tree of an ancestor of `head`, and only unread
/// docs differ since: then the crate gates cannot change. Any doubt says no.
fn docs_only_since_stamp(stamps: &Path, head: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(stamps) else {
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
                .any(|name| !unread_doc(name))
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
    use super::unread_doc;
    use regex_lite::Regex;

    #[test]
    fn the_unread_set_is_the_readme_and_markdown_under_docs() {
        for file in ["README.md", "docs/a.md", "docs/conventions/core.md"] {
            assert!(unread_doc(file), "{file}");
        }
        for file in [
            "README",
            "docs/a.txt",
            "docs/a.md.rs",
            "a/README.md",
            "plugins/core/README.md",
            ".claude/hooks/README.md",
            ".claude/worker/worker-prompt.md",
            "tools/hooks-rs/NOTES.md",
            "setup.sh",
        ] {
            assert!(!unread_doc(file), "{file}");
        }
    }

    /// A file the crate reads from the repository, by an include macro or from the manifest's
    /// directory, is never in the unread set: the crate's gates would then be skipped for a run
    /// that changes what a test opens. A statement that opens such a path names it in a string
    /// literal.
    #[test]
    fn no_source_or_test_of_the_crate_reads_a_file_of_the_unread_set() {
        let markers = [
            ["include_", "str!"].concat(),
            ["include_", "bytes!"].concat(),
            ["CARGO_", "MANIFEST_DIR"].concat(),
        ];
        let literal = Regex::new("\"([^\"]*)\"").expect("the literal pattern");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![root.join("build.rs")];
        for dir in ["src", "tests"] {
            for entry in std::fs::read_dir(root.join(dir)).expect("list the crate") {
                let path = entry.expect("read an entry").path();
                if path.extension().is_some_and(|ext| ext == "rs") {
                    files.push(path);
                }
            }
        }
        let mut statements = 0;
        for file in files {
            let text = std::fs::read_to_string(&file).expect("read a crate file");
            let lines: Vec<&str> = text.lines().collect();
            for (start, line) in lines.iter().enumerate() {
                if !markers.iter().any(|marker| line.contains(marker.as_str())) {
                    continue;
                }
                statements += 1;
                // The statement runs to the first line that ends it, a few lines at most.
                let end = (start..lines.len().min(start + 6))
                    .find(|&i| lines[i].contains(';'))
                    .unwrap_or(start);
                for found in literal.captures_iter(&lines[start..=end].join("\n")) {
                    let mut path = &found[1];
                    while let Some(rest) =
                        path.strip_prefix('/').or_else(|| path.strip_prefix("../"))
                    {
                        path = rest;
                    }
                    assert!(
                        !unread_doc(path),
                        "{}:{} reads {path}, which verify skips the crate gates for; take it out of unread_doc",
                        file.display(),
                        start + 1
                    );
                }
            }
        }
        assert!(
            statements > 0,
            "the scan found no reader, so it checks nothing"
        );
    }
}
