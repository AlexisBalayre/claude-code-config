//! Whether a worker's sandbox leaves it a way to sign its commits.

use crate::common::{claude_dir, git, Config};
use crate::worker_reads::names_no_path;
use serde_json::Value;
use std::path::{Path, PathBuf};

const OFF: &str = "or turn commit.gpgsign off in this repository";

/// The settings a worker's sandbox is built from beside `project.env`: its template, which the
/// launch appends to, and the files Claude Code loads.
pub(crate) fn settings_files(main: &Path, template: &Value) -> Vec<Value> {
    let managed = Path::new(if cfg!(target_os = "macos") {
        "/Library/Application Support/ClaudeCode"
    } else {
        "/etc/claude-code"
    });
    let dropped = std::fs::read_dir(managed.join("managed-settings.d"))
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|file| file.extension().is_some_and(|ext| ext == "json"));
    [
        main.join(".claude/settings.json"),
        main.join(".claude/settings.local.json"),
        claude_dir().join("settings.json"),
        managed.join("managed-settings.json"),
    ]
    .into_iter()
    .chain(dropped)
    .filter_map(|file| serde_json::from_slice(&std::fs::read(file).ok()?).ok())
    .chain([template.clone()])
    .collect()
}

/// The strings of the list at `pointer` in each of `files`.
pub(crate) fn listed<'a>(files: &'a [Value], pointer: &'a str) -> impl Iterator<Item = &'a str> {
    files
        .iter()
        .filter_map(move |file| file.pointer(pointer)?.as_array())
        .flatten()
        .filter_map(Value::as_str)
}

/// `path` with `~/` expanded, and links resolved when it exists.
pub(crate) fn real(path: &str) -> PathBuf {
    let path = match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(path),
    };
    path.canonicalize().unwrap_or(path)
}

/// Whether the `excludedCommands` entry `entry` may run a commit outside the sandbox. It has
/// the syntax of a `Bash(...)` permission rule, where an entry with no `*` is an exact match.
fn may_commit(entry: &str) -> bool {
    let entry = match entry.strip_suffix(":*") {
        Some(prefix) => format!("{prefix} *"),
        None => entry.to_owned(),
    };
    let mut words = entry.split_whitespace();
    match words.next() {
        Some("git") => words
            .next()
            .is_some_and(|sub| !["clone", "fetch", "ls-remote", "push"].contains(&sub)),
        // A wildcard that can spell `git`: `*`, `g*`, `git*`.
        first => first
            .and_then(|word| word.split_once('*'))
            .is_some_and(|(literal, _)| "git".starts_with(literal)),
    }
}

/// Refuses the launch of a worker that could not sign its commits, and returns a warning when
/// the launcher cannot settle it. `template` is the worker's settings template, `agent` says
/// the launch opens an SSH agent's socket, `denied` holds the credential paths it hides from
/// reads, and `main` is the main checkout.
pub(crate) fn check(
    main: &Path,
    config: &Config,
    template: &Value,
    agent: bool,
    denied: &[String],
) -> Result<Option<String>, String> {
    let read = |args: &[&str]| git(main, &[&["config"], args].concat()).unwrap_or_default();
    if read(&["--type=bool", "--get", "commit.gpgsign"]) != "true" {
        return Ok(None);
    }
    let format = read(&["--default=openpgp", "--get", "gpg.format"]);
    let program = match read(&["--get", &format!("gpg.{format}.program")]) {
        program if program.is_empty() && format == "openpgp" => read(&["--get", "gpg.program"]),
        program => program,
    };
    let stock: &[&str] = match format.as_str() {
        "ssh" => &["ssh-keygen"],
        "x509" => &["gpgsm"],
        _ => &["gpg", "gpg2"],
    };
    let custom = Path::new(&program)
        .file_name()
        .is_some_and(|name| !stock.iter().any(|tool| name == *tool));
    let files = settings_files(main, template);
    // git runs outside the sandbox, or with a config this cannot see.
    let unseen = config
        .get("WORKER_EXCLUDED_COMMANDS")
        .split_whitespace()
        .chain(listed(&files, "/sandbox/excludedCommands"))
        .any(may_commit)
        || template.pointer("/sandbox/enabled") == Some(&Value::Bool(false))
        || files.iter().any(|file| {
            file["env"]
                .as_object()
                .is_some_and(|env| env.keys().any(|name| name.starts_with("GIT_CONFIG")))
        });
    let allowed = config.get("WORKER_ALLOWED_READS");
    let reopened: Vec<&str> = allowed
        .split_whitespace()
        .chain(listed(&files, "/sandbox/filesystem/allowRead"))
        .collect();
    let unnamed = reopened.iter().any(|path| names_no_path(path));
    if custom || unseen || unnamed {
        return Ok(None);
    }
    // Any socket the settings open may be an agent's.
    let agent = agent
        || listed(&files, "/sandbox/network/allowUnixSockets")
            .next()
            .is_some()
        || files.iter().any(|file| {
            file.pointer("/sandbox/network/allowAllUnixSockets") == Some(&Value::Bool(true))
        });
    let open: Vec<PathBuf> = reopened.into_iter().map(real).collect();
    let hidden = |path: &Path| {
        denied.iter().any(|deny| path.starts_with(real(deny)))
            && !open.iter().any(|allow| path.starts_with(allow))
    };
    let refuse = |why: String| {
        Err(format!(
            "commit signing is on (commit.gpgsign) and the worker could not sign: {why}"
        ))
    };
    if format != "ssh" {
        let home = std::env::var("GNUPGHOME")
            .ok()
            .filter(|dir| !dir.is_empty());
        let home = real(home.as_deref().unwrap_or("~/.gnupg"));
        if hidden(&home) && !open.iter().any(|allow| allow.starts_with(&home)) {
            return refuse(format!(
                "its sandbox hides {}. Sign with SSH (gpg.format=ssh), {OFF}. Listing that folder in WORKER_ALLOWED_READS is not known to be enough, as the sandbox opens no socket to gpg-agent",
                home.display()
            ));
        }
        return Ok(Some(format!(
            "commit.gpgsign is on with gpg.format={format}: the sandbox opens no socket to gpg-agent, so the worker may fail to sign"
        )));
    }
    let key = read(&["--type=path", "--get", "user.signingkey"]);
    // git takes these two forms as the key itself, which only an agent can sign with.
    if key.starts_with("key::") || key.starts_with("ssh-") {
        return if agent {
            Ok(None)
        } else {
            refuse(format!("user.signingkey is a literal public key, and the sandbox reaches no SSH agent. Set WORKER_SSH_AGENT_SOCK (macOS) to an agent of the workers' own, holding only that key, {OFF}"))
        };
    }
    // With no key named, gpg.ssh.defaultKeyCommand picks one.
    if key.is_empty() {
        return Ok(None);
    }
    let file = real(&main.join(&key).display().to_string());
    let stem = key.strip_suffix(".pub").unwrap_or(&key);
    if agent {
        // ssh-keygen needs the public key, from the file named or the `.pub` beside it.
        let public = real(&main.join(format!("{stem}.pub")).display().to_string());
        return Ok((hidden(&file) && hidden(&public)).then(|| {
            format!(
                "commit.gpgsign is on and the sandbox hides {}: list it in WORKER_ALLOWED_READS, or the worker may fail to sign",
                public.display()
            )
        }));
    }
    // A certificate, `<key>-cert.pub`, shares its key's private file.
    let private = key.strip_suffix("-cert.pub").unwrap_or(stem);
    let private = real(&main.join(private).display().to_string());
    match [file, private].into_iter().find(|path| hidden(path)) {
        Some(path) => refuse(format!(
            "its sandbox hides {}. Set WORKER_SSH_AGENT_SOCK (macOS) to an agent of the workers' own, holding only the signing key, and list the .pub in WORKER_ALLOWED_READS; or list there a key of the workers' own, as a worker can read and post what is listed; {OFF}",
            path.display()
        )),
        None => Ok(None),
    }
}
