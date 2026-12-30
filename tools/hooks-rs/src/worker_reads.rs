//! The calls the permission hook knows to change no file, and the one write it knows to be the
//! worker's own: its status line. Also the test for a command that only reads, stages or commits.

use crate::common::{git_command, neutral_config, refuse_worktree_config, Config};
use crate::unreviewed_script::main_checkout;
use crate::worker_expand::{loops, marked, substitutions};
use crate::worker_launch::{denied_reads, launch_denies};
use crate::worker_merge::hidden_pattern;
use regex_lite::Regex;
use std::collections::{HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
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
                // zsh's RC_QUOTES reads `''` inside single quotes as a literal quote.
                if after.starts_with('\'') {
                    return None;
                }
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

/// Whether `path` is a glob or relative, so it names no file or folder to compare with.
pub(crate) fn names_no_path(path: &str) -> bool {
    path.contains(['*', '?', '[']) || !(path.starts_with('/') || path.starts_with("~/"))
}

/// `WORKER_READ_ROOTS`: what a known read may name beside the worktree.
pub(crate) struct Roots {
    open: Vec<PathBuf>,
    /// Every path the launch denies, and the paths the project reopens to the sandbox, which a
    /// broad root would hold.
    stores: Vec<PathBuf>,
}

impl Roots {
    /// The space-separated absolute or `~/` paths of `WORKER_READ_ROOTS` in `config`. A relative
    /// or missing one is dropped, and all of them when what the launch denies cannot be listed
    /// (it needs the main checkout and the absolute state directory `work`), or
    /// `WORKER_ALLOWED_READS` holds a glob or a relative path, which names no path to refuse.
    pub(crate) fn new(config: &Config, work: Option<&Path>) -> Roots {
        let [value, reopened] =
            ["WORKER_READ_ROOTS", "WORKER_ALLOWED_READS"].map(|key| config.get(key));
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let real = |path: &str| {
            let path = match path.strip_prefix("~/") {
                Some(rest) => home.as_ref()?.join(rest),
                None => PathBuf::from(path),
            };
            path.is_absolute().then(|| path.canonicalize().ok())?
        };
        let unnamed = reopened.split_whitespace().any(names_no_path);
        let open: Vec<PathBuf> = value.split_whitespace().filter_map(real).collect();
        let launched = main_checkout()
            .zip(work.filter(|work| work.is_absolute()))
            .map(|(main, work)| launch_denies(&main, work, &config.get("WORKER_MCP_CONFIG")));
        match (!unnamed && !open.is_empty()).then(|| denied_reads().ok().zip(launched)) {
            Some(Some((denied, launched))) => Roots {
                open,
                stores: denied
                    .iter()
                    .chain(&launched)
                    .map(String::as_str)
                    .chain(reopened.split_whitespace())
                    .filter_map(real)
                    .collect(),
            },
            _ => Roots {
                open: Vec::new(),
                stores: Vec::new(),
            },
        }
    }

    /// Whether the real path `path` lies in a root and in no credential store, in any letter
    /// case, with no name below that root that the sandbox hides.
    fn hold(&self, path: &Path) -> bool {
        let folded = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
        let Ok(hidden) = Regex::new(&format!("(?i){}", hidden_pattern())) else {
            return false;
        };
        self.open.iter().any(|top| {
            path.strip_prefix(top).is_ok_and(|rest| {
                !rest
                    .iter()
                    .any(|name| hidden.is_match(&name.to_string_lossy()))
            })
        }) && !self
            .stores
            .iter()
            .any(|store| folded(path).starts_with(folded(store)))
    }
}

/// A call whose every command is a known read.
pub(crate) struct Reads {
    /// The directories it may run git in.
    pub(crate) git_dirs: Vec<PathBuf>,
    /// Whether every file it names lies in the worktree or a read root, or is a handoff of the
    /// worker's own.
    pub(crate) contained: bool,
}

/// The call as known reads, run from `cwd` in the worktree `root` by `worker`, whose handoffs
/// are in the state directory `work`. No git command and no `ls` with an unlisted option reads in `roots`.
pub(crate) fn known_reads(
    command: &str,
    cwd: &str,
    root: &str,
    roots: &Roots,
    work: Option<&Path>,
    worker: &str,
) -> Option<Reads> {
    let (written, inner) = substitutions(&loops(command)?)?;
    let commands = parse(&written).filter(|commands| !commands.is_empty())?;
    let mut dir = PathBuf::from(cwd);
    // Every directory the shell may be in: a `cd` in a pipe, after `&&` or `||`, or one that
    // fails, leaves it where it was, so each one adds to the list.
    let mut dirs = vec![dir.clone()];
    let mut git_dirs = Vec::new();
    let mut contained = true;
    let mut judged = 0;
    let all_read = commands.iter().all(|command| {
        let words: Vec<&str> = command.iter().map(String::as_str).collect();
        let marks: Vec<usize> = words.iter().flat_map(|word| marked(word)).collect();
        if !marks.is_empty() {
            // Each `$(...)` is text for `echo` or `printf` to print, never its format, and
            // a known read of its own wherever the shell may run it.
            let format = if words.get(1) == Some(&"--") { 2 } else { 1 };
            let format_is_text = marked(words.get(format).unwrap_or(&"")).is_empty();
            let prints = match words.first() {
                Some(&"echo") => true,
                Some(&"printf") => format_is_text,
                _ => false,
            };
            if !prints || !marked(words[0]).is_empty() {
                return false;
            }
            for at in marks {
                judged += 1;
                let Some(text) = inner.get(at) else {
                    return false;
                };
                for from in dirs.clone() {
                    let Some(reads) = from
                        .to_str()
                        .and_then(|from| known_reads(text, from, root, roots, work, worker))
                    else {
                        return false;
                    };
                    if !reads.contained {
                        return false;
                    }
                    for at in reads.git_dirs {
                        if !git_dirs.contains(&at) {
                            git_dirs.push(at);
                        }
                    }
                }
            }
        }
        if let ["cd", target] = words.as_slice() {
            let entered =
                inside(&dir, target, root).filter(|path| plain_target(target) && path.is_dir());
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
        if words.first() == Some(&"git") {
            for at in &dirs {
                if !git_dirs.contains(at) {
                    git_dirs.push(at.clone());
                }
            }
        }
        // git opens some option values from the top of the checkout, not from where it runs.
        let top = (words.first() == Some(&"git")).then(|| PathBuf::from(root));
        // Given two directories outside the checkout, git prints every file in them.
        let roots = (top.is_none() && lists_named_only(&words)).then_some(roots);
        contained &= !searches(&words)
            && file_operands(&words).iter().all(|(word, whole)| {
                dirs.iter().chain(&top).all(|at| {
                    let path = at.join(word);
                    !(*whole && path.is_dir()) && readable(&path, root, roots, work, worker)
                })
            });
        read_only(&words)
    });
    // Every marker stands in a command that was judged.
    (all_read && judged == inner.len()).then_some(Reads {
        git_dirs,
        contained,
    })
}

/// Whether the command goes looking for files to read: a recursive grep, or a git search or
/// diff of files git does not track. Such a read opens files that no word names.
fn searches(command: &[&str]) -> bool {
    match command {
        ["grep" | "egrep" | "fgrep", args @ ..] => args.iter().any(|arg| {
            // ugrep also recurses for an `--include` glob that holds a `/`, given in the same
            // word or the next, so every `--include` counts.
            if arg.starts_with("--") {
                return arg.starts_with("--recursive") || arg.starts_with("--include");
            }
            // A digit is a depth to ugrep, which then recurses.
            arg.strip_prefix('-').is_some_and(|cluster| {
                cluster
                    .chars()
                    .take_while(|flag| !"eABCm".contains(*flag))
                    .any(|flag| flag == 'r' || flag.is_ascii_digit())
            })
        }),
        // git takes any prefix of a long option, and `--unified` is no option of its grep.
        ["git", args @ ..] => args.iter().any(|arg| {
            arg.starts_with("--no-i") || args.contains(&"grep") && arg.starts_with("--u")
        }),
        _ => false,
    }
}

/// Whether the command lists only what its words name. An `ls` does when every option is one
/// that neither walks down a directory nor follows a link: `ls` is often an alias of eza or
/// lsd, whose `-R`, `-L`, `-T` and `--tree` list names that no word gives.
fn lists_named_only(command: &[&str]) -> bool {
    const LONG: [&str; 20] = [
        "all",
        "almost-all",
        "author",
        "classify",
        "color",
        "directory",
        "file-type",
        "format",
        "group-directories-first",
        "human-readable",
        "inode",
        "kibibytes",
        "literal",
        "no-group",
        "numeric-uid-gid",
        "quote-name",
        "reverse",
        "si",
        "size",
        "sort",
    ];
    match command {
        ["ls", args @ ..] => listed_options(args, "1AaBbCcdFfGgHhiklmnopqrSstUuvx", "", &LONG),
        _ => true,
    }
}

/// The words of a command that it could open as a file, the value of a `--name=value` option
/// included, each marked when a directory there would be read through.
pub(crate) fn file_operands<'a>(command: &[&'a str]) -> Vec<(&'a str, bool)> {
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
    let through = matches!(program, "diff" | "grep" | "egrep" | "fgrep");
    // The script of a sed or awk is text, which a `/` in it would make a path.
    let script = matches!(program, "sed" | "awk")
        .then(|| script_of(args))
        .flatten();
    let mut skipped = false;
    args.iter()
        .copied()
        .filter(|arg| {
            let is_script = !skipped && Some(*arg) == script;
            skipped |= is_script;
            !is_script
        })
        .chain(values)
        .map(|word| (word, through))
        // With no file, a grep that does not recurse reads its input.
        .chain(implied.map(|word| (word, false)))
        .collect()
}

/// Whether no step of `path`, nor of a link on its way, lies under `/proc` or `/dev`. A name
/// there, `/proc/self/cwd` say, stands for another file in each process, so what this hook
/// resolves is not what the program opens.
pub(crate) fn same_to_all(path: &Path) -> bool {
    let mut left: VecDeque<OsString> = path.iter().map(OsStr::to_owned).collect();
    let mut at = PathBuf::new();
    // The kernel gives up on a chain of 40 links.
    let mut links = 0;
    while let Some(part) = left.pop_front() {
        if part == ".." {
            at.pop();
            continue;
        }
        at.push(part);
        if at.starts_with("/proc") || at.starts_with("/dev") {
            return false;
        }
        if let Ok(target) = at.read_link() {
            links += 1;
            if links > 40 {
                return false;
            }
            at.pop();
            for part in target.iter().rev() {
                left.push_front(part.to_owned());
            }
        }
    }
    true
}

/// Whether what `path` names, after links, lies in the worktree `root` or in `roots`, or is a
/// handoff of `worker`, and is no file with a second hard link, which could be any file of the
/// user's. A path that names nothing is judged by the deepest part of it that exists, and lies
/// in no root: what appears there later can be a name `hold` refuses.
fn readable(
    path: &Path,
    root: &str,
    roots: Option<&Roots>,
    work: Option<&Path>,
    worker: &str,
) -> bool {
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
    // A directory counts its subdirectories among its links.
    let linked = real
        .metadata()
        .map_or(true, |meta| !meta.is_dir() && meta.nlink() > 1);
    let shared = || roots.is_some_and(|roots| roots.hold(&real));
    same_to_all(path) && !climbs && !linked && (inside || found == path && (shared() || own()))
}

/// Whether git, run in `dir`, reads the config of the session's own repository, takes the
/// worktree `root` as its checkout, meets no submodule and reads its tracked files there. git
/// runs the programs a config names (core.fsmonitor, a diff, textconv or filter driver), a
/// worker can write another repository's config, and a submodule has its own.
pub(crate) fn own_repository(dir: &Path, root: &str) -> bool {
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
        && refuse_worktree_config(Path::new(&common)).is_ok()
        && asked(&["rev-parse", "--show-toplevel"])
            .and_then(|out| String::from_utf8(out).ok())
            .and_then(|path| Path::new(path.trim_end_matches('\n')).canonicalize().ok())
            // With its `.git` file moved aside, a worktree reads the checkout around it.
            .filter(|top| {
                Path::new(root)
                    .canonicalize()
                    .is_ok_and(|root| root == *top)
            })
            .zip(asked(&["ls-files", "-z", "--stage", ":/"]))
            .is_some_and(|(top, listed)| plain_entries(dir, &top, &listed))
}

/// Whether the listing of the checkout `top`, taken in `dir`, holds no submodule and no file
/// in a directory that a link takes out of `top`: `git grep` reads a file through such a link.
fn plain_entries(dir: &Path, top: &Path, listed: &[u8]) -> bool {
    let mut parents = HashSet::new();
    listed
        .split(|c| *c == 0)
        .filter(|entry| !entry.is_empty())
        .all(|entry| {
            let Some(name) = entry.splitn(2, |c| *c == b'\t').nth(1) else {
                return false;
            };
            let mut parent = dir.join(OsStr::from_bytes(name));
            parent.pop();
            !entry.starts_with(b"160000 ")
                && (parents.contains(&parent) || {
                    let kept = match parent.canonicalize() {
                        Ok(real) => real.starts_with(top),
                        // git finds no file there either.
                        Err(error) => error.kind() == ErrorKind::NotFound,
                    };
                    parents.insert(parent);
                    kept
                })
        })
}

/// Whether a `cd` to this target enters the directory it names, in whatever shell runs it.
pub(crate) fn plain_target(target: &str) -> bool {
    // bash searches CDPATH, and zsh cdpath, for a target that starts with neither `/` nor
    // `./`, and a shell can set either where this hook cannot see it.
    (target.starts_with('/') || target.starts_with("./"))
        // The shell drops a `..` from the text before it follows links, so a target with one
        // could resolve here to another directory than it enters.
        && !Path::new(target)
            .components()
            .any(|part| part == Component::ParentDir)
}

/// The real path of `target`, seen from `dir`, when it lies in the worktree `root`.
pub(crate) fn inside(dir: &Path, target: &str, root: &str) -> Option<PathBuf> {
    let named = dir.join(target);
    let path = named.canonicalize().ok()?;
    (same_to_all(&named) && path.starts_with(Path::new(root).canonicalize().ok()?)).then_some(path)
}

/// Whether the command is a known read, which changes no file of the user's: a listed program
/// with no option that writes or runs another, or a listed git subcommand with no pager and no
/// option that writes its output to a file.
pub(crate) fn read_only(command: &[&str]) -> bool {
    let Some((&program, args)) = command.split_first() else {
        return false;
    };
    match program {
        "true" | "head" | "tail" | "ls" | "echo" | "cut" | "tr" | "readlink" | "basename"
        | "dirname" | "pwd" => true,
        // The shell's cat can be an alias of bat, whose long options run a pager program.
        "cat" => listed_options(args, "AbeEnstTuv", "", &[]),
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
        "sed" => script_read(args, "nEr", SED),
        "awk" => script_read(args, "", AWK),
        "git" => git_read(args),
        "sort" => sort_read(args),
        "uniq" => uniq_read(args),
        "date" => args.iter().all(|arg| *arg == "-u" || arg.starts_with('+')),
        "printf" => printf_read(args),
        "test" => test_read(args),
        "[" => matches!(args.split_last(), Some((&"]", rest)) if test_read(rest)),
        "set" => set_read(args),
        _ => false,
    }
}

/// Whether the command only reads, stages or commits: a known read, a `git add` of plain paths
/// or a listed `git commit`.
pub(crate) fn reads_stages_or_commits(command: &[&str]) -> bool {
    match command {
        ["git", "add", paths @ ..] => paths
            .iter()
            .all(|path| *path == "--" || !path.starts_with('-')),
        ["git", "commit", options @ ..] => commit_listed(options),
        _ => read_only(command),
    }
}

/// A `git commit` whose options are all among `-a`/`--all`, `-q`/`--quiet`, `-s`/`--signoff`,
/// `--amend`, `--no-edit`, `-m`/`--message` and `-F`/`--file`, with no pathspec, and with a
/// message source, without which git opens an editor. `-e`, `-t` and `--trailer` run a program.
fn commit_listed(options: &[&str]) -> bool {
    let flags = |cluster: &str| cluster.chars().all(|c| "aqs".contains(c));
    let mut message = false;
    let mut options = options.iter();
    while let Some(&option) = options.next() {
        match option {
            "--all" | "--quiet" | "--signoff" | "--amend" => {}
            "--no-edit" => message = true,
            "--message" | "--file" if options.next().is_some() => message = true,
            _ if option.starts_with("--message=") || option.starts_with("--file=") => {
                message = true
            }
            _ => {
                let Some(cluster) = option.strip_prefix('-').filter(|c| !c.is_empty()) else {
                    return false;
                };
                let Some(at) = cluster.find(['m', 'F']) else {
                    if !flags(cluster) {
                        return false;
                    }
                    continue;
                };
                // The value is the rest of the cluster, or the next word.
                if !flags(&cluster[..at]) || at + 1 == cluster.len() && options.next().is_none() {
                    return false;
                }
                message = true;
            }
        }
    }
    message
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

/// What a sed or awk script may be, to print and nothing else: an address (a line, `$`, or a
/// regex of plain characters, with no bracket expression, whose `/` would end it for some seds
/// and not for others) and `p`; a line or regex condition and `{print $N, ...}`. A script
/// that can write, run or read another file (`w`, `r`, `e`, `system`, `getline`, a redirect or
/// pipe) matches no part of this, and neither does anything the shell would expand.
const SED: &str = r"^[ \t]*(?:ADDR(?:[ \t]*,[ \t]*ADDR)?)?[ \t]*p(?:[ \t]*;[ \t]*(?:ADDR(?:[ \t]*,[ \t]*ADDR)?)?[ \t]*p)*[ \t]*;?[ \t]*$";
const AWK: &str = r"^[ \t]*(?:COND)?[ \t]*(?:\{[ \t]*print(?:[ \t]+FIELD(?:[ \t]*,[ \t]*FIELD)*)?[ \t]*;?[ \t]*\})?[ \t]*$";

/// Whether the words of a sed or awk call are a print-only script and files: its options are
/// the short flags in `flags` (sed must hold `-n`; awk takes `-F` and one of `,:;|`), no other.
fn script_read(args: &[&str], flags: &str, shape: &str) -> bool {
    let Some(script) = script_of(args) else {
        return false;
    };
    let regex = r"[A-Za-z0-9 _.*+?^$|():@%=<>,-]+";
    let addr = format!(r"(?:[0-9]+|\$|/{regex}/)");
    let cond = format!(r"(?:NR[ \t]*(?:==|!=|<=|>=|<|>)[ \t]*[0-9]+|/{regex}/)");
    let field = r"\$(?:[0-9]+|NF)";
    let shape = shape
        .replace("ADDR", &addr)
        .replace("COND", &cond)
        .replace("FIELD", field);
    let sed = !flags.is_empty();
    let options = args.iter().filter(|arg| is_option(arg));
    let listed = options.clone().all(|arg| {
        if sed {
            let cluster = &arg[1..];
            cluster.chars().all(|flag| flags.contains(flag))
        } else {
            arg.len() == 3 && arg.starts_with("-F") && ",:;|".contains(&arg[2..])
        }
    });
    // A sed that prints each line twice, or one whose `-n` is no flag, is no print-only read.
    let quiet = !sed || options.clone().any(|arg| arg[1..].contains('n'));
    quiet
        && listed
        && !script.trim().is_empty()
        && Regex::new(&shape).is_ok_and(|shape| shape.is_match(script))
}

/// Whether a word is an option: it starts with `-` and is no lone `-`, the name of the input.
fn is_option(arg: &str) -> bool {
    arg.starts_with('-') && arg != "-"
}

/// The script of a sed or awk call: its first word that is no option, and the files follow.
fn script_of<'a>(args: &[&'a str]) -> Option<&'a str> {
    args.iter().find(|arg| !is_option(arg)).copied()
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
        // --batch, by any prefix, takes the names of the objects to print from the input, and
        // --unpacked goes with --batch-all-objects.
        && !(*sub == "cat-file"
            && args.iter().any(|arg| arg.starts_with("--b") || arg.starts_with("--u")))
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

// env and $ENV print the environment, which can hold a token. A module (include, import,
// modulemeta, sought along -L) and -f read a file this check does not see.
fn jq_read(args: &[&str]) -> bool {
    !args.iter().any(|arg| {
        [
            "env",
            "ENV",
            "include",
            "import",
            "modulemeta",
            "--from-file",
            "--library-path",
        ]
        .iter()
        .any(|word| arg.contains(word))
            || arg.starts_with('-') && !arg.starts_with("--") && arg.contains(['f', 'L'])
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

// A second operand is the file uniq writes, and a uniq that stops at its first operand takes
// any word after it, `-c` included, as one.
fn uniq_read(args: &[&str]) -> bool {
    let mut args = args.iter();
    let mut operands = 0;
    while let Some(&arg) = args.next() {
        if operands > 0 {
            operands += 1;
        } else if matches!(arg, "-f" | "-s") {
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
        && std::fs::symlink_metadata(target)
            .map_or(true, |meta| meta.is_file() && meta.nlink() == 1)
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
