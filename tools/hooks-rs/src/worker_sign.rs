//! Whether a worker's sandbox leaves it a way to sign its commits.

use crate::common::{git, Config};
use std::path::{Path, PathBuf};

const OFF: &str = "or turn commit.gpgsign off in this repository";

/// `path` with `~/` expanded and links resolved, or as written when it does not exist.
fn real(path: &str) -> PathBuf {
    let path = match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(path),
    };
    path.canonicalize().unwrap_or(path)
}

/// Refuses the launch of a worker that could not sign its commits, and returns a warning when
/// the launcher cannot settle it. `agent` says the sandbox opens an SSH agent's socket, `denied`
/// holds the paths it hides from reads, and `main` is the main checkout.
pub(crate) fn check(
    main: &Path,
    config: &Config,
    agent: bool,
    denied: &[String],
) -> Result<Option<String>, String> {
    let read = |args: &[&str]| git(main, &[&["config"], args].concat()).unwrap_or_default();
    if read(&["--type=bool", "--get", "commit.gpgsign"]) != "true" {
        return Ok(None);
    }
    let format = read(&["--get", "gpg.format"]);
    let format = if format.is_empty() {
        "openpgp"
    } else {
        &format
    };
    let custom = !read(&["--get", &format!("gpg.{format}.program")]).is_empty()
        || format == "openpgp" && !read(&["--get", "gpg.program"]).is_empty();
    let unsandboxed = config
        .get("WORKER_EXCLUDED_COMMANDS")
        .split_whitespace()
        .any(|entry| entry == "git" || entry.starts_with("git:"));
    let reopened = config.get("WORKER_ALLOWED_READS");
    // A glob or a relative path names no folder to compare with.
    let unnamed = reopened.split_whitespace().any(|path| {
        path.contains(['*', '?', '[']) || !(path.starts_with('/') || path.starts_with("~/"))
    });
    if custom || unsandboxed || unnamed {
        return Ok(None);
    }
    let open: Vec<PathBuf> = reopened.split_whitespace().map(real).collect();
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
            refuse(format!("user.signingkey is a literal public key, and the sandbox reaches no SSH agent. Set WORKER_SSH_AGENT_SOCK (macOS) to an agent that holds it, {OFF}"))
        };
    }
    // With no key named, gpg.ssh.defaultKeyCommand picks one.
    if key.is_empty() {
        return Ok(None);
    }
    let file = real(&main.join(&key).display().to_string());
    let private = key.strip_suffix(".pub").unwrap_or(&key);
    if agent {
        // ssh-keygen needs the public key, from the file named or the `.pub` beside it.
        let public = real(&main.join(format!("{private}.pub")).display().to_string());
        return Ok((hidden(&file) && hidden(&public)).then(|| {
            format!(
                "commit.gpgsign is on and the sandbox hides {}: list it in WORKER_ALLOWED_READS, or the worker may fail to sign",
                public.display()
            )
        }));
    }
    let private = real(&main.join(private).display().to_string());
    match [file, private].into_iter().find(|path| hidden(path)) {
        Some(path) => refuse(format!(
            "its sandbox hides {}. List it in WORKER_ALLOWED_READS, or set WORKER_SSH_AGENT_SOCK (macOS) to an agent that holds the key and list the .pub there, {OFF}",
            path.display()
        )),
        None => Ok(None),
    }
}
