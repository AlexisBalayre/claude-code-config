//! `app-token`: mint the GitHub App's installation token for this repository, into the `gh`
//! configuration of the state directory. It alone reads the App's private key, and runs outside
//! any sandbox, from `watch` and `worker-launch`.

use crate::common::{
    agent_work, ensure_dir, in_worker, pin_repository, read_nofollow, same_place, Config,
};
use crate::worker_reads::names_no_path;
use crate::worker_sign::{listed, real, settings_files};
use crate::{pinned, worker_launch};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A token lives an hour: one this old is renewed.
const RENEW_AFTER: Duration = Duration::from_secs(30 * 60);
/// One this old is not used, so that it outlives the call that takes it.
pub(crate) const USE_WITHIN: Duration = Duration::from_secs(55 * 60);
pub(crate) const RENEWER: &str = "close any `watch` window, then start `.claude/bin/claude-hooks workers`, whose watch renews it, or run `.claude/bin/claude-hooks app-token`, which renews one 30 minutes old or more, or minted for another App or repository that no other checkout holds";
const API: &str = "https://api.github.com";

/// The App's id, or None with no App set. From the main checkout's `project.env` alone.
pub(crate) fn app_id(config: &Config) -> Option<String> {
    let id = config.own("GITHUB_APP_ID").unwrap_or_default().trim();
    (!id.is_empty()).then(|| id.to_owned())
}

/// The `gh` configuration folder that holds the token, in the state directory `work`.
pub(crate) fn config_dir(work: &Path) -> PathBuf {
    work.join("gh-config")
}

/// The first line of the token file: the App and repository its token was minted for. GitHub
/// takes no account of case in a repository's name.
fn record(id: &str, slug: &str) -> String {
    format!("# app {id}, repository {}\n", slug.to_ascii_lowercase())
}

/// What starts the second line of the token file: the main checkout that minted the token.
const OWNER: &str = "# checkout ";

/// The line naming `main` as the checkout that holds the token. Empty for a path that would not
/// stay on its line.
fn owner_line(main: &Path) -> String {
    let path = main.canonicalize().ok();
    path.as_deref()
        .and_then(Path::to_str)
        .filter(|path| !path.contains(char::is_control))
        .map_or_else(String::new, |path| format!("{OWNER}{path}\n"))
}

/// An error when the token in `work` is another checkout's: one saved under another record than
/// `record`, by a checkout that still sets an App, or whose `project.env` cannot be read.
fn unheld(main: &Path, work: &Path, record: &str) -> Result<(), String> {
    let file = config_dir(work).join("hosts.yml");
    let saved = read_nofollow(&file).unwrap_or_default();
    let owner = saved
        .lines()
        .nth(1)
        .and_then(|line| line.strip_prefix(OWNER));
    let Some(owner) = owner.filter(|_| !saved.starts_with(record)) else {
        return Ok(());
    };
    if same_place(Path::new(owner), main)
        || Config::read(owner).is_ok_and(|config| app_id(&config).is_none())
    {
        return Ok(());
    }
    Err(format!(
        "{} holds the token of the checkout {owner}, which shares this state directory: give this checkout its own AGENT_WORK, a folder directly under ~/.agent-work/ with the App's key in its private/, or, if that checkout no longer uses this state directory, close its `watch` window, stop its workers and delete the file",
        file.display()
    ))
}

/// The token in `work`, when it was written less than `age` ago, for the App `id` and the
/// repository that origin names in the main checkout `main`.
pub(crate) fn token(main: &Path, work: &Path, id: &str, age: Duration) -> Option<String> {
    let file = config_dir(work).join("hosts.yml");
    let written = file.symlink_metadata().ok()?.modified().ok()?;
    // A time ahead of the clock tells no age.
    if !written.elapsed().is_ok_and(|elapsed| elapsed < age) {
        return None;
    }
    let record = record(id, &worker_launch::origin_slug(main).ok()?);
    let saved = read_nofollow(&file)?;
    saved.strip_prefix(&record)?.lines().find_map(|line| {
        let token = line.trim().strip_prefix("oauth_token:")?.trim();
        (!token.is_empty()).then(|| token.to_owned())
    })
}

/// base64url with no padding.
fn base64(bytes: &[u8]) -> Result<String, String> {
    let text = piped("openssl", &["base64", "-A"], bytes)?;
    let text = String::from_utf8_lossy(&text);
    let text = text.trim_end().trim_end_matches('=');
    Ok(text.replace('+', "-").replace('/', "_"))
}

/// What `program` prints when `input` is its standard input.
fn piped(program: &str, args: &[&str], input: &[u8]) -> Result<Vec<u8>, String> {
    let failed = |error: std::io::Error| format!("{program}: {error}");
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).map_err(failed)?;
    }
    let out = child.wait_with_output().map_err(failed)?;
    if !out.status.success() {
        return Err(format!("{program} failed (its error is above)"));
    }
    Ok(out.stdout)
}

/// The App's JSON web token, signed with the key `key` and good for ten minutes.
fn jwt(id: &str, key: &Path) -> Result<String, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    // A minute back, for a clock ahead of GitHub's.
    let claims = json!({"iat": now - 60, "exp": now + 540, "iss": id});
    let body = format!(
        "{}.{}",
        base64(br#"{"alg":"RS256","typ":"JWT"}"#)?,
        base64(claims.to_string().as_bytes())?
    );
    let key = key.to_str().ok_or("the key's path is not UTF-8")?;
    let signature = piped(
        "openssl",
        &["dgst", "-sha256", "-sign", key],
        body.as_bytes(),
    )?;
    Ok(format!("{body}.{}", base64(&signature)?))
}

/// Call GitHub as the App, and return the string `field` of its answer. The whole request goes
/// on curl's standard input, so no process argument holds the token.
fn call(jwt: &str, path: &str, body: Option<&Value>, field: &str) -> Result<String, String> {
    let quoted = |text: &str| text.replace('\\', r"\\").replace('"', "\\\"");
    let mut request = format!(
        "url = \"{API}{path}\"\nheader = \"Authorization: Bearer {jwt}\"\nheader = \"Accept: application/vnd.github+json\"\nuser-agent = \"claude-hooks\"\n"
    );
    if let Some(body) = body {
        request += &format!("data = \"{}\"\n", quoted(&body.to_string()));
    }
    // -q first: no ~/.curlrc of the user's applies.
    let args = ["-q", "--silent", "--show-error", "--max-time", "10"];
    let answer = piped(
        "curl",
        &[&args[..], &["--config", "-"]].concat(),
        request.as_bytes(),
    )?;
    let answer: Value = serde_json::from_slice(&answer)
        .map_err(|_| format!("GitHub's answer to {path} is no JSON"))?;
    let found = &answer[field];
    found
        .as_str()
        .map(str::to_owned)
        .or_else(|| found.as_u64().map(|number| number.to_string()))
        .ok_or_else(|| {
            let message = answer["message"].as_str().unwrap_or("no message");
            format!("GitHub refused {path}: {message}")
        })
}

/// Write the token under its `record`, for its owner alone, into the folder `dir`. Renamed over
/// the old one, so a running worker's `gh` reads a whole file.
fn store(dir: &Path, record: &str, token: &str) -> std::io::Result<()> {
    ensure_dir(dir)?;
    let next = dir.join(format!("hosts.yml.{}", std::process::id()));
    let _ = std::fs::remove_file(&next);
    let written = std::fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&next)
        .and_then(|mut file| write!(file, "{record}github.com:\n    oauth_token: {token}\n"))
        .and_then(|()| std::fs::rename(&next, dir.join("hosts.yml")));
    if written.is_err() {
        let _ = std::fs::remove_file(&next);
    }
    written
}

/// Mint a new token unless the one in `work` is under half an hour old and was minted for this
/// App and repository, or is another checkout's (`unheld`). `main` is the main checkout, whose
/// origin names the one repository the token reaches.
pub(crate) fn refresh(main: &Path, work: &Path, id: &str) -> Result<(), String> {
    if token(main, work, id, RENEW_AFTER).is_some() {
        return Ok(());
    }
    if !id.bytes().all(|c| c.is_ascii_digit()) {
        return Err("GITHUB_APP_ID must be the App's numeric id".into());
    }
    let slug = worker_launch::origin_slug(main)?;
    let record = record(id, &slug);
    unheld(main, work, &record)?;
    let key = work.join("private/github-app.pem");
    if !key.is_file() {
        return Err(format!("no private key of the App at {}", key.display()));
    }
    let (_, name) = slug.split_once('/').unwrap_or_default();
    let jwt = jwt(id, &key)?;
    let installation = call(&jwt, &format!("/repos/{slug}/installation"), None, "id")?;
    let token = call(
        &jwt,
        &format!("/app/installations/{installation}/access_tokens"),
        Some(&json!({"repositories": [name]})),
        "token",
    )?;
    // It lands in a YAML file and an environment variable.
    if !token.bytes().all(|c| c.is_ascii_graphic()) {
        return Err("GitHub gave a token that is not one word".into());
    }
    let dir = config_dir(work);
    store(&dir, &(record + &owner_line(main)), &token)
        .map_err(|error| format!("{}: {error}", dir.display()))
}

/// How GitHub's tokens start.
const PREFIXES: [&str; 6] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"];

/// The entry of `allowed`, the `allowRead` paths, that reopens to a worker's sandbox a store
/// holding the App's key or a GitHub token of the user.
fn reopened<'a>(main: &Path, work: &Path, allowed: &[&'a str]) -> Option<&'a str> {
    let moved = |variable: &str| std::env::var(variable).ok().filter(|dir| !dir.is_empty());
    let xdg = moved("XDG_CONFIG_HOME");
    let mut stores = vec![work.join("private")];
    let fixed = [
        "~/Library/Keychains",
        "~/.netrc",
        "~/.git-credentials",
        "~/.config/git/credentials",
    ];
    stores.extend(fixed.map(real));
    stores.extend(
        xdg.iter()
            .map(|dir| real(&format!("{dir}/git/credentials"))),
    );
    let folders = [
        Some("~/.config/gh".to_owned()),
        moved("GH_CONFIG_DIR"),
        xdg.map(|dir| format!("{dir}/gh")),
    ];
    // With a keychain, `hosts.yml` holds no token and a worker may read it.
    stores.extend(folders.into_iter().flatten().filter_map(|dir| {
        let hosts = real(&dir).join("hosts.yml");
        std::fs::read_to_string(&hosts)
            .is_ok_and(|text| text.contains("oauth_token"))
            .then_some(hosts)
    }));
    allowed.iter().copied().find(|allow| {
        // A glob or a `..` could name any of them.
        if allow.contains(['*', '?', '[']) || allow.contains("..") {
            return true;
        }
        // A bare `~` is the home folder too.
        let allow = if *allow == "~" { "~/" } else { allow };
        let path = if names_no_path(allow) {
            main.join(allow)
        } else {
            real(allow)
        };
        let path: PathBuf = path.components().collect();
        stores
            .iter()
            .any(|store| store.starts_with(&path) || path.starts_with(store))
    })
}

fn is_token(value: &str) -> bool {
    PREFIXES.iter().any(|prefix| value.starts_with(prefix))
}

/// An error when the settings `files` a worker loads in the checkout `base`, with the `allowRead`
/// paths `own`, would give it the App's key or a GitHub token of the user.
pub(crate) fn check_settings(
    base: &Path,
    work: &Path,
    own: &str,
    files: &[Value],
) -> Result<(), String> {
    let allowed: Vec<&str> = own
        .split_whitespace()
        .chain(listed(files, "/sandbox/filesystem/allowRead"))
        .collect();
    if let Some(path) = reopened(base, work, &allowed) {
        return Err(format!(
            "with GITHUB_APP_ID set, no allowRead may reopen the App's key or a GitHub token of yours: remove `{path}`"
        ));
    }
    let envs = files.iter().filter_map(|file| file["env"].as_object());
    for (name, value) in envs.flatten() {
        if ["GH_CONFIG_DIR", "GH_TOKEN", "GITHUB_TOKEN"].contains(&name.as_str())
            || value.as_str().is_some_and(is_token)
        {
            return Err(format!(
                "a settings file's env sets {name}, which would replace the bot's token or give the worker yours: remove it"
            ));
        }
    }
    Ok(())
}

/// The variables the sandbox of a worker with the App unsets, so it holds no GitHub token but
/// the bot's: an error when the settings it loads would give it the user's. `template` is the
/// worker's settings template.
pub(crate) fn worker_denies(
    main: &Path,
    work: &Path,
    config: &Config,
    template: &Value,
) -> Result<BTreeSet<String>, String> {
    let files = settings_files(main, template);
    check_settings(main, work, &config.get("WORKER_ALLOWED_READS"), &files)?;
    let mut names: BTreeSet<String> = ["GH_TOKEN", "GITHUB_TOKEN"].map(str::to_owned).into();
    names.extend(std::env::vars_os().filter_map(|(name, value)| {
        value
            .to_str()
            .is_some_and(is_token)
            .then(|| name.into_string().ok())
            .flatten()
    }));
    Ok(names)
}

pub fn run(args: &[String]) {
    let fail = |message: String| -> ! {
        eprintln!("app-token: {message}");
        exit(2)
    };
    if !args.is_empty() {
        fail("usage: claude-hooks app-token".into())
    }
    if in_worker() {
        fail("a worker never mints a token".into())
    }
    pin_repository("app-token");
    let common = pinned::common_dir(".").unwrap_or_else(|reason| fail(reason));
    let main = Path::new(&common).parent().unwrap_or(Path::new("/"));
    let Some(id) = app_id(&Config::load(main)) else {
        println!("app-token: GITHUB_APP_ID is unset, so there is nothing to mint");
        return;
    };
    let work =
        agent_work(main).unwrap_or_else(|| fail("no state directory: set AGENT_WORK".into()));
    refresh(main, &work, &id).unwrap_or_else(|error| fail(error));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkout_path_with_a_control_character_goes_unrecorded() {
        let root = std::env::temp_dir().join(format!("owner-line-{}", std::process::id()));
        let (plain, broken) = (root.join("repo"), root.join("re\npo"));
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::create_dir_all(&broken).unwrap();
        let line = format!("{OWNER}{}\n", plain.canonicalize().unwrap().display());
        assert_eq!(owner_line(&plain), line);
        assert_eq!(owner_line(&broken), "");
        let _ = std::fs::remove_dir_all(&root);
    }
}
