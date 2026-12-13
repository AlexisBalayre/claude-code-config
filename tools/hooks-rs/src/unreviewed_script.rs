//! Whether a worker's call runs what a reviewer saw. The script check of `worker-secrets` is an
//! accident check: it knows a few plain forms and lets every other pass, so it is no sandbox. The
//! skill check of `worker-permission` allows only what it can compare.

use crate::common::project_dir;
use crate::worker_permission::{shell_words, split_commands};
use crate::worker_reads::read_only;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The first command of `call` that runs, in a plain form, a script no reviewer saw.
pub(crate) fn unreviewed_script(call: &str, cwd: &str) -> Option<String> {
    // A newline ends a command as `;` does, but the splitter reads it as a blank. Escaped
    // backslashes step aside, so that the newline after one is no continuation.
    let text = call
        .replace(r"\\", "\0")
        .replace("\\\n", "")
        .replace('\n', " ; ")
        .replace('\0', r"\\");
    let words = shell_words(&text)?;
    let commands: Vec<&[String]> = words
        .split(|word| matches!(word.as_str(), ";" | "&&" | "||" | "|" | "|&" | "&"))
        .filter(|command| !command.is_empty())
        .collect();
    let moves = commands.iter().any(|command| command[0] == "cd");
    commands.iter().enumerate().find_map(|(at, command)| {
        let script = script(command)?;
        let asks = moves && Path::new(script).is_relative()
            || commands
                .iter()
                .enumerate()
                .any(|(other, command)| other != at && writes(command))
            || !reviewed(&Path::new(cwd).join(script));
        asks.then(|| command.join(" "))
    })
}

/// The literal path of the script a command runs, in the forms this check knows.
fn script(command: &[String]) -> Option<&str> {
    let (first, mut args) = command.split_first()?;
    let path = match first.as_str() {
        "bash" | "sh" | "zsh" | "source" | "." => loop {
            let (arg, rest) = args.split_first()?;
            args = rest;
            match arg.strip_prefix('-') {
                Some(flags) if !flags.is_empty() && flags.chars().all(|c| "euxo".contains(c)) => {
                    // `-o` takes the next word, as in `-euo pipefail`.
                    if flags.ends_with('o') {
                        args = args.get(1..)?;
                    }
                }
                Some(_) => return None,
                None => break arg,
            }
        },
        path if path.contains('/') && path.ends_with(".sh") => first,
        _ => return None,
    };
    let literal =
        !path.starts_with(['<', '>', '(', ')']) && !path.contains(['$', '*', '?', '~', '`']);
    literal.then_some(path)
}

/// Whether the command can change a file: it is no `cd` or known read, or it redirects.
fn writes(command: &[String]) -> bool {
    // `split_commands` drops only a redirect that names its descriptor.
    let mut named: Vec<String> = Vec::new();
    for word in command {
        if matches!(word.as_str(), ">" | ">>" | "&>" | ">&") {
            if !matches!(named.last().map(String::as_str), Some("1" | "2")) {
                named.push("1".to_owned());
            }
            named.push(if word == ">&" { ">&" } else { ">" }.to_owned());
        } else {
            named.push(word.clone());
        }
    }
    split_commands(named).is_none_or(|commands| {
        commands.iter().any(|command| {
            let words: Vec<&str> = command.iter().map(String::as_str).collect();
            words.first() != Some(&"cd") && !read_only(&words)
        })
    })
}

/// Whether the file is the worktree's, byte for byte the main checkout's file at the same path.
/// That is the trunk's copy: a working file, since the worker can move a ref.
fn reviewed(file: &Path) -> bool {
    let (Some(main), Ok(file), Ok(worktree)) = (
        main_checkout(),
        file.canonicalize(),
        Path::new(&project_dir()).canonicalize(),
    ) else {
        return false;
    };
    // The worktrees lie under the main checkout: none of their files is the trunk's copy.
    let own = worktree
        .parent()
        .filter(|siblings| !main.starts_with(siblings))
        .unwrap_or(&worktree);
    file.strip_prefix(&worktree).is_ok_and(|path| {
        main.join(path).canonicalize().is_ok_and(|trunk| {
            !trunk.starts_with(own)
                && std::fs::read(&file)
                    .is_ok_and(|text| std::fs::read(trunk).is_ok_and(|trunk| trunk == text))
        })
    })
}

fn main_checkout() -> Option<PathBuf> {
    let common = std::env::var_os("AGENT_GIT_COMMON_DIR")?;
    let main = Path::new(&common)
        .parent()
        .filter(|main| main.is_absolute())?;
    main.canonicalize().ok()
}

/// Whether a `Skill` call loads a skill as the trunk has it: one of the repository's own, every
/// file the main checkout's, or one of the plugins a worker loads from the main checkout.
pub(crate) fn reviewed_skill(name: &str) -> bool {
    let (plugin, skill) = match name.split_once(':') {
        Some((plugin, skill)) => (Some(plugin), skill),
        None => (None, name),
    };
    // No `/` or `.`: a directory-scoped name and a path are neither.
    let plain = !skill.is_empty()
        && skill
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    let Some(main) = main_checkout().filter(|_| plain) else {
        return false;
    };
    match plugin {
        // The two `worker-launch` passes with `--plugin-dir`: what loads is the main checkout's
        // copy, whatever the worktree's `plugins/` holds. A skill or command nested in a worktree
        // directory of the plugin's name could take the same name, by its directory, file or
        // frontmatter, so any `.claude` there keeps the grant route.
        Some(plugin @ ("review" | "core")) => {
            let nested = Path::new(&project_dir()).join(plugin).join(".claude");
            let plugin = main.join("plugins").join(plugin);
            nested.symlink_metadata().is_err()
                && plugin.join(".claude-plugin/plugin.json").is_file()
                && plugin.join("skills").join(skill).join("SKILL.md").is_file()
        }
        Some(_) => false,
        None => {
            let dir = Path::new(".claude/skills").join(skill);
            let own = Path::new(&project_dir()).join(&dir);
            // The names too: a file the branch dropped or added changes the skill as well.
            tree(&own).is_some_and(|files| {
                files.contains(Path::new("SKILL.md"))
                    && tree(&main.join(&dir)).is_some_and(|trunk| trunk == files)
                    && files.iter().all(|file| reviewed(&own.join(file)))
            })
        }
    }
}

/// The files below `dir`, or `None` where it is no plain directory tree: it is or holds a link or
/// a special file, or cannot be read.
fn tree(dir: &Path) -> Option<BTreeSet<PathBuf>> {
    if !std::fs::symlink_metadata(dir).ok()?.is_dir() {
        return None;
    }
    let mut files = BTreeSet::new();
    for entry in std::fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let name = PathBuf::from(entry.file_name());
        let kind = entry.file_type().ok()?;
        if kind.is_dir() {
            files.extend(tree(&entry.path())?.into_iter().map(|file| name.join(file)));
        } else if kind.is_file() {
            files.insert(name);
        } else {
            return None;
        }
    }
    Some(files)
}
