//! The calls the permission hook knows to change no file, and the one write it knows to be the
//! worker's own: its status line.

use crate::common::{git_command, neutral_config, worktree_config_off};
use regex_lite::Regex;
use std::path::{Component, Path, PathBuf};

/// The commands of a call the shell runs exactly as written, split at `|`, `||`, `&&`, `;` and
/// newlines: plain characters and quoted text that expands nothing, with `2>/dev/null` and
/// `2>&1` dropped. None for anything else, such as an expansion, a glob, a brace, a comment, a
/// backslash outside quotes, a subshell, a background `&` or any other redirect.
pub(crate) fn parse(command: &str) -> Option<Vec<Vec<String>>> {
    let mut commands = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut rest = command;
    while let Some(c) = rest.chars().next() {
        if word.is_none() {
            let dropped = ["2>/dev/null", "2>&1"].iter().find_map(|redirect| {
                rest.strip_prefix(redirect).filter(|after| {
                    after.is_empty() || after.starts_with([' ', '\t', '\n', ';', '|', '&'])
                })
            });
            if let Some(after) = dropped {
                rest = after;
                continue;
            }
        }
        rest = &rest[c.len_utf8()..];
        match c {
            ' ' | '\t' => commands.last_mut()?.extend(word.take()),
            '\n' | ';' | '|' | '&' => {
                let doubled = rest.strip_prefix(c).filter(|_| matches!(c, '|' | '&'));
                if c == '&' && doubled.is_none() {
                    return None;
                }
                rest = doubled.unwrap_or(rest);
                commands.last_mut()?.extend(word.take());
                commands.push(Vec::new());
            }
            '\'' => {
                let (quoted, after) = rest.split_once('\'')?;
                word.get_or_insert_default().push_str(quoted);
                rest = after;
            }
            '"' => {
                let text = word.get_or_insert_default();
                let mut chars = rest.chars();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '$' | '`' => return None,
                        '\\' => match chars.next()? {
                            '\n' => {}
                            c @ ('$' | '`' | '"' | '\\') => text.push(c),
                            c => text.extend(['\\', c]),
                        },
                        c => text.push(c),
                    }
                }
                rest = chars.as_str();
            }
            // `[`, `]`, `!`, `=` and `!=` stand only as whole words, as `test` takes them: inside
            // a word the first three are patterns, and zsh expands a leading `=` to a path.
            '[' | ']' | '!' | '=' if word.is_none() => {
                let mut alone = String::from(c);
                if let Some(after) = rest.strip_prefix('=').filter(|_| c == '!') {
                    alone.push('=');
                    rest = after;
                }
                if !(rest.is_empty() || rest.starts_with([' ', '\t', '\n', ';', '|', '&'])) {
                    return None;
                }
                word = Some(alone);
            }
            '=' => word.get_or_insert_default().push(c),
            c if c.is_ascii_alphanumeric() || "_./:@%+,-".contains(c) => {
                word.get_or_insert_default().push(c)
            }
            _ => return None,
        }
    }
    commands.last_mut()?.extend(word);
    commands.retain(|command| !command.is_empty());
    Some(commands)
}

/// A call whose every command is a known read.
pub(crate) struct Reads {
    /// The directories it may run git in.
    pub(crate) git_dirs: Vec<PathBuf>,
    /// Whether every file it names lies in the worktree or is a handoff of the worker's own.
    pub(crate) contained: bool,
}

/// The call as known reads, run from `cwd` in the worktree `root` by `worker`, whose handoffs
/// are in the state directory `work`.
pub(crate) fn known_reads(
    command: &str,
    cwd: &str,
    root: &str,
    work: Option<&Path>,
    worker: &str,
) -> Option<Reads> {
    let commands = parse(command).filter(|commands| !commands.is_empty())?;
    let mut dir = PathBuf::from(cwd);
    // Every directory the shell may be in: a `cd` in a pipe, after `&&` or `||`, or one that
    // fails, leaves it where it was, so each one adds to the list.
    let mut dirs = vec![dir.clone()];
    let mut git_dirs = Vec::new();
    let mut contained = true;
    commands
        .iter()
        .all(|command| {
            let words: Vec<&str> = command.iter().map(String::as_str).collect();
            if let ["cd", target] = words.as_slice() {
                // bash searches CDPATH before the current directory, except for a target that
                // starts at the root or at `.`.
                let searched = std::env::var_os("CDPATH").is_some_and(|paths| !paths.is_empty())
                    && !(target.starts_with('/') || Path::new(target).starts_with("."));
                // The shell drops a `..` from the text before it follows links, so a target
                // with one could resolve here to another directory than it enters.
                let plain = !searched
                    && !target.starts_with(['-', '+'])
                    && !Path::new(target)
                        .components()
                        .any(|part| part == Component::ParentDir);
                let entered = inside(&dir, target, root).filter(|path| plain && path.is_dir());
                let Some(entered) = entered else {
                    return false;
                };
                dir = entered;
                for from in dirs.clone() {
                    if from.join(target).is_dir() {
                        let Some(path) = inside(&from, target, root) else {
                            return false;
                        };
                        if !dirs.contains(&path) {
                            dirs.push(path);
                        }
                    }
                }
                return true;
            }
            match words.first() {
                Some(&"git") => {
                    for at in &dirs {
                        if !git_dirs.contains(at) {
                            git_dirs.push(at.clone());
                        }
                    }
                }
                Some(&"rustfmt") if !dirs.iter().all(|at| picks_no_toolchain(at, root)) => {
                    return false;
                }
                _ => {}
            }
            contained &= file_operands(&words).iter().all(|(word, whole)| {
                dirs.iter().all(|at| {
                    let path = at.join(word);
                    // diff opens the files inside a directory, through any link there.
                    !(*whole && path.is_dir()) && readable(&path, root, work, worker)
                })
            });
            read_only(&words, &dir, root)
        })
        .then_some(Reads {
            git_dirs,
            contained,
        })
}

/// The words of a command that it could open as a file, the value of a `--name=value` option
/// included, each marked when a directory there would be read through.
fn file_operands<'a>(command: &[&'a str]) -> Vec<(&'a str, bool)> {
    let Some((&program, args)) = command.split_first() else {
        return Vec::new();
    };
    // These take text and names, and open no file they are given.
    let text = [
        "true", "echo", "printf", "set", "date", "pwd", "tr", "basename", "dirname",
    ];
    if text.contains(&program) {
        return Vec::new();
    }
    // ls and grep read the directory they run in when given no file.
    let implied = matches!(program, "ls" | "grep" | "egrep" | "fgrep").then_some(".");
    let values = args
        .iter()
        .filter_map(|arg| Some(arg.strip_prefix("--")?.split_once('=')?.1));
    args.iter()
        .copied()
        .chain(values)
        .chain(implied)
        .map(|word| (word, program == "diff"))
        .collect()
}

/// Whether what `path` names, after links, lies in the worktree `root` or is a handoff of
/// `worker`. A path that names nothing is judged by the deepest part of it that exists.
fn readable(path: &Path, root: &str, work: Option<&Path>, worker: &str) -> bool {
    let Some(found) = path.ancestors().find(|at| at.symlink_metadata().is_ok()) else {
        return false;
    };
    let climbs = path.strip_prefix(found).map_or(true, |rest| {
        rest.components().any(|part| part == Component::ParentDir)
    });
    // A link to nothing fails here.
    let Ok(real) = found.canonicalize() else {
        return false;
    };
    let inside = Path::new(root)
        .canonicalize()
        .is_ok_and(|top| real.starts_with(top));
    let own = || {
        work.zip(real.to_str())
            .is_some_and(|(work, real)| own_handoff(real, work, worker))
    };
    !climbs && (inside || found == path && own())
}

/// Whether git, run in `dir`, reads the config of the session's own repository and meets no
/// submodule. git runs the programs a config names (core.fsmonitor, a diff, textconv or filter
/// driver), a worker can write another repository's config, and a submodule has its own.
pub(crate) fn own_repository(dir: &Path) -> bool {
    let Ok(common) = std::env::var("AGENT_GIT_COMMON_DIR") else {
        return false;
    };
    let asked = |args: &[&str]| {
        let mut git = git_command();
        // This hook runs outside the sandbox, and `dir` is the worker's choice.
        git.envs(neutral_config()).arg("-C").arg(dir).args(args);
        let out = git.output().ok()?;
        out.status.success().then_some(out.stdout)
    };
    let own = Path::new(&common).canonicalize().ok();
    let found = asked(&["rev-parse", "--git-common-dir"])
        .and_then(|out| String::from_utf8(out).ok())
        .and_then(|path| dir.join(path.trim_end_matches('\n')).canonicalize().ok());
    // A directory with no repository finds none, and fails the listing below.
    found == own
        && worktree_config_off(&common)
        && asked(&["ls-files", "-z", "--stage", ":/"]).is_some_and(|listed| {
            !listed
                .split(|c| *c == 0)
                .any(|entry| entry.starts_with(b"160000 "))
        })
}

/// The real path of `target`, seen from `dir`, when it lies in the worktree `root`.
fn inside(dir: &Path, target: &str, root: &str) -> Option<PathBuf> {
    let path = dir.join(target).canonicalize().ok()?;
    path.starts_with(Path::new(root).canonicalize().ok()?)
        .then_some(path)
}

/// Whether the command is a known read, which changes no file of the user's: a listed program
/// with no option that writes or runs another, or a listed git subcommand with no pager and no
/// option that writes its output to a file.
pub(crate) fn read_only(command: &[&str], dir: &Path, root: &str) -> bool {
    let Some((&program, args)) = command.split_first() else {
        return false;
    };
    match program {
        "true" | "cat" | "head" | "tail" | "ls" | "echo" | "cut" | "tr" | "readlink"
        | "basename" | "dirname" | "pwd" => true,
        "grep" | "egrep" | "fgrep" => {
            const LONG: [&str; 8] = [
                "color",
                "count",
                "exclude",
                "exclude-dir",
                "include",
                "ignore-case",
                "line-number",
                "recursive",
            ];
            // The shell's grep can be ugrep, which has options that run a program or write a
            // file, and -f, -R and -S open files that no operand names.
            listed_options(args, "abcEFGhHiIlLnoPqrsvwx0123456789", "eABCm", &LONG)
        }
        // -X reads a file glued to it, and -l runs another program.
        "diff" => listed_options(args, "abBiNqrsuwy0123456789", "U", &["brief", "unified"]),
        // --files0-from, by any prefix, takes the names of the files from another.
        "wc" => !args.iter().any(|arg| arg.starts_with("--f")),
        "jq" => jq_read(args),
        "git" => git_read(args),
        "sort" => sort_read(args),
        "uniq" => uniq_read(args),
        "date" => args.iter().all(|arg| *arg == "-u" || arg.starts_with('+')),
        "printf" => printf_read(args),
        "test" => test_read(args),
        "[" => matches!(args.split_last(), Some((&"]", rest)) if test_read(rest)),
        "set" => set_read(args),
        "rustfmt" => rustfmt_read(args, dir, root),
        _ => false,
    }
}

/// Whether every option of `args` is listed: short flags in `flags`, then perhaps one in
/// `valued`, which takes the rest of its word, or a long option named in `long`.
fn listed_options(args: &[&str], flags: &str, valued: &str, long: &[&str]) -> bool {
    args.iter().all(|arg| {
        if let Some(option) = arg.strip_prefix("--") {
            let name = option.split_once('=').map_or(option, |(name, _)| name);
            return name.is_empty() || long.contains(&name);
        }
        let Some(cluster) = arg.strip_prefix('-') else {
            return true;
        };
        let rest = cluster.trim_start_matches(|flag| flags.contains(flag));
        rest.is_empty() || rest.starts_with(|flag| valued.contains(flag))
    })
}

fn git_read(mut rest: &[&str]) -> bool {
    while let ["-c", "core.pager=cat", after @ ..] | ["--no-pager" | "-P", after @ ..] = rest {
        rest = after;
    }
    let [sub, args @ ..] = rest else {
        return false;
    };
    // The short option that takes a file glued to it, which no operand check would see.
    let reads_file = match *sub {
        "grep" => Some('f'),
        "blame" => Some('S'),
        "ls-files" => Some('X'),
        _ => None,
    };
    [
        "status",
        "show",
        "diff",
        "log",
        "blame",
        "grep",
        "cat-file",
        "ls-tree",
        "ls-files",
        "rev-parse",
    ]
    .contains(sub)
        // git takes any prefix of a long option, so `--o` stands for --output and
        // --open-files-in-pager alike. `--oneline` in full is itself.
        && !args.iter().any(|arg| {
            arg.starts_with("--o") && *arg != "--oneline"
                || arg
                    .strip_prefix('-')
                    .and_then(|flags| flags.split('-').next())
                    .is_some_and(|flags| {
                        flags.contains('O') || reads_file.is_some_and(|flag| flags.contains(flag))
                    })
        })
}

// env, $ENV and an imported module print the environment, which can hold a token, and -f takes
// the filter from a file this check does not read.
fn jq_read(args: &[&str]) -> bool {
    !args.iter().any(|arg| {
        ["env", "ENV", "include", "import", "--from-file"]
            .iter()
            .any(|word| arg.contains(word))
            || arg.starts_with('-') && !arg.starts_with("--") && arg.contains('f')
    })
}

// -o writes a file, -T names where to write, and a long option can be --compress-program, so
// only these short flags pass.
fn sort_read(args: &[&str]) -> bool {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(flags) = arg.strip_prefix('-') else {
            continue;
        };
        for (at, flag) in flags.char_indices() {
            if matches!(flag, 'k' | 't') {
                if at + 1 == flags.len() {
                    args.next();
                }
                break;
            }
            if !"bcCdfghiMmnRrsuVz".contains(flag) {
                return false;
            }
        }
    }
    true
}

// A second operand is the file uniq writes.
fn uniq_read(args: &[&str]) -> bool {
    let mut args = args.iter();
    let mut operands = 0;
    while let Some(&arg) = args.next() {
        if matches!(arg, "-f" | "-s") {
            let number = |value: &&str| value.bytes().all(|c| c.is_ascii_digit());
            if !args.next().is_some_and(number) {
                return false;
            }
        } else if let Some(flags) = arg.strip_prefix('-').filter(|flags| !flags.is_empty()) {
            if !flags.chars().all(|flag| "cdiu".contains(flag)) {
                return false;
            }
        } else {
            operands += 1;
        }
    }
    operands <= 1
}

// zsh's printf assigns a variable with -v (PATH, say), and reads the argument of a numeric
// conversion as arithmetic, which can run a command: only %s and %% pass.
fn printf_read(args: &[&str]) -> bool {
    let format = match args {
        ["--", format, ..] => format,
        [format, ..] if !format.starts_with('-') => format,
        _ => return false,
    };
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c == '%' && !matches!(chars.next(), Some('s' | '%')) {
            return false;
        }
    }
    true
}

// zsh reads the operands of -eq and its kin, of -t and the subscript of -v as arithmetic, which
// can run a command: only the file and string tests pass.
fn test_read(args: &[&str]) -> bool {
    const SAFE: [&str; 11] = [
        "-d", "-e", "-f", "-h", "-L", "-n", "-r", "-s", "-w", "-x", "-z",
    ];
    args.iter()
        .all(|arg| !arg.starts_with('-') || SAFE.contains(arg))
}

// Options only: `set -- a` and `set -A name` assign parameters, and a bare `set` prints them all.
fn set_read(args: &[&str]) -> bool {
    let mut args = args.iter();
    let mut any = false;
    while let Some(arg) = args.next() {
        let Some(flags) = arg.strip_prefix(['-', '+']) else {
            return false;
        };
        let (flags, named) = flags
            .strip_suffix('o')
            .map_or((flags, false), |flags| (flags, true));
        if !named && flags.is_empty() || !flags.chars().all(|flag| matches!(flag, 'e' | 'u')) {
            return false;
        }
        let known = |name: &&str| matches!(*name, "errexit" | "nounset" | "pipefail");
        if named && !args.next().is_some_and(known) {
            return false;
        }
        any = true;
    }
    any
}

// Behind rustup, a rust-toolchain file at or above the directory can name the binary to run.
fn picks_no_toolchain(dir: &Path, root: &str) -> bool {
    let toolchain = |at: &Path| {
        ["rust-toolchain", "rust-toolchain.toml"]
            .iter()
            .any(|name| at.join(name).exists())
    };
    let (Some(from), Ok(top)) = (inside(dir, ".", root), Path::new(root).canonicalize()) else {
        return false;
    };
    !from
        .ancestors()
        .take_while(|at| at.starts_with(&top))
        .any(toolchain)
}

// --check writes nothing. Any other option could (--emit, --print-config), so none passes.
fn rustfmt_read(args: &[&str], dir: &Path, root: &str) -> bool {
    if !picks_no_toolchain(dir, root) {
        return false;
    }
    let mut args = args.iter();
    let (mut checks, mut files) = (false, 0);
    let year = |value: &str| !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit());
    while let Some(&arg) = args.next() {
        if arg == "--check" {
            checks = true;
        } else if arg == "--edition" {
            if !args.next().is_some_and(|value| year(value)) {
                return false;
            }
        } else if let Some(value) = arg.strip_prefix("--edition=") {
            if !year(value) {
                return false;
            }
        } else if !arg.starts_with('-') && inside(dir, arg, root).is_some_and(|path| path.is_file())
        {
            files += 1;
        } else {
            return false;
        }
    }
    checks && files > 0
}

/// Whether the call appends one line, stamped by a literal `date -u`, to a handoff of `worker`
/// in the state directory `work`, and does nothing else.
pub(crate) fn status_append(command: &str, work: &Path, worker: &str) -> bool {
    // Inside the quotes nothing expands but the one date, and no backslash or control byte can
    // end the quotes or start a second line.
    let text = r#"[^"$`\\\x00-\x1f\x7f]*"#;
    let date = r"\$\(date -u \+'(?:%[YmdHMSFRT]|[-: TZ])*'\)";
    let Ok(shape) = Regex::new(&format!(
        r#"^echo "{text}{date}{text}" >> ([A-Za-z0-9_./@+-]+)$"#
    )) else {
        return false;
    };
    let Some(target) = shape
        .captures(command.trim_matches([' ', '\t', '\n']))
        .and_then(|found| found.get(1))
        .map(|target| target.as_str())
    else {
        return false;
    };
    // The worker writes handoffs/, so a link there could aim the append at another file.
    own_handoff(target, work, worker)
        && std::fs::symlink_metadata(target).map_or(true, |meta| meta.is_file())
}

/// Whether `target` is the path of a dated handoff of `worker` in the state directory `work`.
fn own_handoff(target: &str, work: &Path, worker: &str) -> bool {
    [Some(work.to_path_buf()), work.canonicalize().ok()]
        .iter()
        .flatten()
        .any(|work| {
            target
                .strip_prefix(&format!("{}/handoffs/", work.display()))
                .and_then(|name| name.strip_suffix(&format!("-{worker}.md")))
                .is_some_and(|day| {
                    day.len() == 10
                        && day.bytes().enumerate().all(|(at, c)| match at {
                            4 | 7 => c == b'-',
                            _ => c.is_ascii_digit(),
                        })
                })
        })
}
