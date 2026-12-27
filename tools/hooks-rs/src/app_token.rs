//! `app-token`: mint the GitHub App's installation token for this repository, into the `gh`
//! configuration of the state directory. It alone reads the App's private key, and runs outside
//! any sandbox, from `watch` and `worker-launch`.

use crate::common::{agent_work, ensure_dir, in_worker, read_nofollow, write_nofollow, Config};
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
pub(crate) const RENEWER: &str = "start `.claude/bin/claude-hooks workers`, whose watch renews it";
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

/// The token in `work`, when it was written less than `age` ago.
pub(crate) fn token(work: &Path, age: Duration) -> Option<String> {
    let file = config_dir(work).join("hosts.yml");
    let written = file.symlink_metadata().ok()?.modified().ok()?;
    if written.elapsed().is_ok_and(|elapsed| elapsed >= age) {
        return None;
    }
    read_nofollow(&file)?.lines().find_map(|line| {
        let token = line.trim().strip_prefix("oauth_token:")?.trim();
        (!token.is_empty()).then(|| token.to_owned())
    })
}

/// base64url with no padding.
fn base64(bytes: &[u8]) -> String {
    const SET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let mut word = [0u8; 4];
        word[1..=chunk.len()].copy_from_slice(chunk);
        let word = u32::from_be_bytes(word);
        for at in 0..=chunk.len() {
            text.push(char::from(SET[(word >> (18 - 6 * at)) as usize & 63]));
        }
    }
    text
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
        base64(br#"{"alg":"RS256","typ":"JWT"}"#),
        base64(claims.to_string().as_bytes())
    );
    let key = key.to_str().ok_or("the key's path is not UTF-8")?;
    let signature = piped(
        "openssl",
        &["dgst", "-sha256", "-sign", key],
        body.as_bytes(),
    )?;
    Ok(format!("{body}.{}", base64(&signature)))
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

/// Write the token, for its owner alone, into the folder `dir`. Renamed over the old one, so a
/// running worker's `gh` reads a whole file.
fn store(dir: &Path, token: &str) -> std::io::Result<()> {
    ensure_dir(dir)?;
    // Without a version, `gh` rewrites the config on start, which a worker's sandbox refuses.
    write_nofollow(&dir.join("config.yml"), b"version: \"1\"\n")?;
    let next = dir.join(format!("hosts.yml.{}", std::process::id()));
    let _ = std::fs::remove_file(&next);
    let written = std::fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&next)
        .and_then(|mut file| write!(file, "github.com:\n    oauth_token: {token}\n"))
        .and_then(|()| std::fs::rename(&next, dir.join("hosts.yml")));
    if written.is_err() {
        let _ = std::fs::remove_file(&next);
    }
    written
}

/// Mint a new token unless the one in `work` is under half an hour old. `main` is the main
/// checkout, whose origin names the one repository the token reaches.
pub(crate) fn refresh(main: &Path, work: &Path, id: &str) -> Result<(), String> {
    if token(work, RENEW_AFTER).is_some() {
        return Ok(());
    }
    if !id.bytes().all(|c| c.is_ascii_digit()) {
        return Err("GITHUB_APP_ID must be the App's numeric id".into());
    }
    let key = work.join("private/github-app.pem");
    if !key.is_file() {
        return Err(format!("no private key of the App at {}", key.display()));
    }
    let slug = worker_launch::origin_slug(main)?;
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
    store(&dir, &token).map_err(|error| format!("{}: {error}", dir.display()))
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
        // A glob could name any of them.
        if allow.contains(['*', '?', '[']) {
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
    let own = config.get("WORKER_ALLOWED_READS");
    let allowed: Vec<&str> = own
        .split_whitespace()
        .chain(listed(&files, "/sandbox/filesystem/allowRead"))
        .collect();
    if let Some(path) = reopened(main, work, &allowed) {
        return Err(format!(
            "with GITHUB_APP_ID set, no allowRead may reopen the App's key or a GitHub token of yours: remove `{path}`"
        ));
    }
    let is_token = |value: &str| PREFIXES.iter().any(|prefix| value.starts_with(prefix));
    let mut names: BTreeSet<String> = ["GH_TOKEN", "GITHUB_TOKEN"].map(str::to_owned).into();
    names.extend(std::env::vars_os().filter_map(|(name, value)| {
        value
            .to_str()
            .is_some_and(is_token)
            .then(|| name.into_string().ok())
            .flatten()
    }));
    let envs = files.iter().filter_map(|file| file["env"].as_object());
    for (name, value) in envs.flatten() {
        if name == "GH_CONFIG_DIR" {
            return Err(
                "a settings file's env sets GH_CONFIG_DIR, which would replace the bot's: remove it"
                    .into(),
            );
        }
        if value.as_str().is_some_and(is_token) {
            names.insert(name.clone());
        }
    }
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
    let common = pinned::common_dir(".").unwrap_or_else(|reason| fail(reason));
    let main = Path::new(&common).parent().unwrap_or(Path::new("/"));
    let Some(id) = app_id(&Config::load(main)) else {
        println!("app-token: GITHUB_APP_ID is unset, so there is nothing to mint");
        return;
    };
    let work =
        agent_work(main).unwrap_or_else(|| fail("no state directory: set AGENT_WORK".into()));
    if let Err(error) = std::fs::create_dir_all(&work) {
        fail(format!("{}: {error}", work.display()))
    }
    refresh(main, &work, &id).unwrap_or_else(|error| fail(error));
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn base64_is_the_url_alphabet_with_no_padding() {
        for (bytes, text) in [
            (&b""[..], ""),
            (b"f", "Zg"),
            (b"fo", "Zm8"),
            (b"foo", "Zm9v"),
            (b"foobar", "Zm9vYmFy"),
            (b"\xfb\xff", "-_8"),
        ] {
            assert_eq!(base64(bytes), text);
        }
    }
}
