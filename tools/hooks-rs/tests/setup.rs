mod common;

use common::{
    executable, git, git_command, path_with, run, sandbox_refuses, write, Output, Refused, TempDir,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// Logs the URL, its last argument. Names v$FAKE_LATEST's page for releases/latest, and lists in
// SHA256SUMS what it last wrote, or what $FAKE_SUMS says. Else fails as curl does or writes a
// binary exiting $FAKE_CURL, which leaves $T/ran when run.
const CURL: &str = r#"#!/bin/sh
for url; do :; done
echo "$url" >>"$T/curl.log"
case $url in
  */releases/latest)
    [ "$FAKE_LATEST" = fail ] && { echo 'curl: (6) Could not resolve host: releases.example' >&2; exit 6; }
    # The tag's page shows only when curl follows redirects and prints the last URL.
    case "$1 $*" in
      -*L*"-w %{url_effective}"*) echo "${url%/latest}/tag/v${FAKE_LATEST:-9.9.9}" ;;
    esac
    exit 0 ;;
  */SHA256SUMS)
    case $FAKE_SUMS in
      absent) echo 'curl: (22) The requested URL returned error: 404' >&2; exit 22 ;;
      fail) echo 'curl: (6) Could not resolve host: releases.example' >&2; exit 6 ;;
      other) sum=$(printf '%064d' 0) ;;
      *) sum=$( (shasum -a 256 2>/dev/null || sha256sum) <"$T/asset" | cut -d' ' -f1) ;;
    esac
    name=claude-hooks-$(uname -s | tr '[:upper:]' '[:lower:]')-$(uname -m)
    case $FAKE_SUMS in
      elsewhere) echo "$sum  claude-hooks-plan9-mips" ;;
      star) echo "$sum *$name" ;;
      *) echo "$sum  $name" ;;
    esac
    exit 0 ;;
esac
case $FAKE_CURL in
  404) echo 'curl: (22) The requested URL returned error: 404' >&2; exit 22 ;;
  fail) echo 'curl: (6) Could not resolve host: releases.example' >&2; exit 6 ;;
esac
while [ "$1" != -o ]; do shift; done
printf '#!/bin/sh\ntouch "%s/ran"\necho fetched\nexit %s\n' "$T" "$FAKE_CURL" >"$2"
cp "$2" "$T/asset"
"#;

// Fails, or leaves a current binary where cargo would: a build in the target dir, an install in
// the root's bin.
const CARGO: &str = r#"#!/bin/sh
[ "$FAKE_CARGO" = ok ] || exit 101
case $1 in
  build) out=${CARGO_TARGET_DIR:-target}/release ;;
  install) while [ "$1" != --root ]; do shift; done; out=$2/bin ;;
esac
mkdir -p "$out"
printf '#!/bin/sh\necho built\n' >"$out/claude-hooks"
chmod +x "$out/claude-hooks"
"#;

// Logs its arguments, and the ref lines of a push, then refuses.
const REFUSING_HOOKS: &str = r#"#!/bin/sh
{ echo "$@"; [ "$1" = pre-push ] && cat; } >>"$T/hooks.log"
exit 1
"#;

/// A throwaway repository holding setup.sh and a crate dir, with a fake curl and a fake cargo on
/// PATH, so nothing is downloaded or built.
struct Repo(TempDir);

impl Repo {
    /// `seed` is the exit code of a binary the checkout already holds.
    fn new(test: &str, seed: Option<u8>) -> Repo {
        let repo = Repo(TempDir::new(test));
        executable(&repo.path("bin/curl"), CURL);
        executable(&repo.path("bin/cargo"), CARGO);
        git(repo.0.path(), &["init", "-q", "repo"]);
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../setup.sh");
        fs::copy(script, repo.path("repo/setup.sh")).expect("copy setup.sh");
        write(
            &repo.path("repo/.claude/project.env"),
            "HOOKS_RELEASE_URL=https://releases.example/download\n",
        );
        fs::create_dir_all(repo.path("repo/tools/hooks-rs")).expect("create the crate dir");
        // A fake binary prints its tag and exits its code for `source-check`, so a case can tell
        // which copy setup.sh kept: 0 is built from the checkout, 1 from other sources, 2 predates
        // the subcommand.
        if let Some(code) = seed {
            executable(
                &repo.binary(),
                &format!("#!/bin/sh\necho seeded\nexit {code}\n"),
            );
        }
        repo
    }

    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }

    fn binary(&self) -> PathBuf {
        self.path("repo/.claude/bin/claude-hooks")
    }

    /// The environment the fakes read.
    fn env<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        command
            .env("PATH", path_with(&[&self.path("bin")]))
            .env("T", self.0.path())
    }

    /// Run setup.sh. `curl` is "404", "fail" or the fetched binary's exit code, `cargo` "ok" or
    /// "fail".
    fn command(&self, curl: &str, cargo: &str) -> Command {
        let mut command = Command::new("bash");
        command
            .arg("setup.sh")
            .current_dir(self.path("repo"))
            .env_clear()
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("FAKE_CURL", curl)
            .env("FAKE_CARGO", cargo);
        self.env(&mut command);
        command
    }

    fn setup(&self, curl: &str, cargo: &str) -> Output {
        run(&mut self.command(curl, cargo), "")
    }

    /// Run the copy of setup.sh that `dir` holds, with the fakes of `setup("fail", "fail")`.
    fn setup_in(&self, dir: &str) -> Output {
        let mut command = self.command("fail", "fail");
        run(command.current_dir(self.path(dir)), "")
    }

    /// The tag the installed binary prints, or None when there is no binary.
    fn kept(&self) -> Option<String> {
        if !self.binary().exists() {
            return None;
        }
        let out = run(&mut Command::new(self.binary()), "");
        Some(out.stdout.trim_end().to_owned())
    }

    /// A fixture git call in `dir` that runs the installed hooks.
    fn git(&self, dir: &str, args: &[&str]) -> Output {
        let mut command = git_command(&self.path(dir));
        run(self.env(&mut command).args(args), "")
    }

    fn hooks_log(&self) -> String {
        fs::read_to_string(self.path("hooks.log")).unwrap_or_default()
    }
}

fn uname(flag: &str) -> String {
    let out = run(Command::new("uname").arg(flag), "");
    out.stdout.trim_end().to_owned()
}

/// This platform as release assets name it.
fn platform() -> String {
    format!("{}-{}", uname("-s").to_lowercase(), uname("-m"))
}

#[test]
fn leaves_a_binary_built_from_the_checkout_alone() {
    let repo = Repo::new("setup-current", Some(0));
    let out = repo.setup("fail", "fail");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!repo.path("curl.log").exists(), "{}", out.text());
}

#[test]
fn fetches_the_release_asset_of_this_platform() {
    let repo = Repo::new("setup-fetch", None);
    let out = repo.setup("0", "fail");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(repo.kept().as_deref(), Some("fetched"), "{}", out.text());
    let asset = format!("claude-hooks-{}", platform());
    let from = "https://releases.example/download";
    assert_eq!(
        fs::read_to_string(repo.path("curl.log")).expect("a curl call"),
        format!("{from}/{asset}\n{from}/SHA256SUMS\n")
    );
}

/// The fixture with a release URL of the shape the template ships, which names no tag.
fn latest(test: &str, seed: Option<u8>) -> Repo {
    let repo = Repo::new(test, seed);
    write(
        &repo.path("repo/.claude/project.env"),
        "HOOKS_RELEASE_URL=https://releases.example/releases/latest/download\n",
    );
    repo
}

#[test]
fn takes_the_latest_tag_once_and_fetches_both_files_from_it() {
    let repo = latest("setup-latest", None);
    let out = repo.setup("0", "fail");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(repo.kept().as_deref(), Some("fetched"), "{}", out.text());
    let releases = "https://releases.example/releases";
    let tag = format!("{releases}/download/v9.9.9");
    let asset = format!("claude-hooks-{}", platform());
    assert_eq!(
        fs::read_to_string(repo.path("curl.log")).expect("curl calls"),
        format!("{releases}/latest\n{tag}/{asset}\n{tag}/SHA256SUMS\n")
    );
}

#[test]
fn refuses_a_binary_it_cannot_check_without_running_it() {
    // name, the sums, the latest tag, what it says.
    let rows = [
        ("unlisted", "other", "9.9.9", "does not match SHA256SUMS"),
        (
            "other-asset",
            "elsewhere",
            "9.9.9",
            "does not match SHA256SUMS",
        ),
        ("sums-error", "fail", "2.0.0", "could not fetch SHA256SUMS"),
        ("sums-absent", "absent", "2.0.1", "has no SHA256SUMS"),
        ("sums-absent-ten", "absent", "10.0.0", "has no SHA256SUMS"),
    ];
    for (name, sums, tag, says) in rows {
        let repo = latest(&format!("setup-{name}"), Some(1));
        // A working cargo: a refusal does not fall back to building.
        let mut command = repo.command("0", "ok");
        command.env("FAKE_SUMS", sums).env("FAKE_LATEST", tag);
        let out = run(&mut command, "");
        assert_eq!(out.code, 1, "{name}: {}", out.text());
        assert!(out.stderr.contains(says), "{name}: {}", out.text());
        assert!(!repo.path("ran").exists(), "{name}: the download ran");
        let part = repo.path("repo/.claude/bin/claude-hooks.part");
        assert!(!part.exists(), "{name}");
        assert_eq!(repo.kept().as_deref(), Some("seeded"), "{name}");
    }
}

// An empty hash would equal the empty answer for an asset SHA256SUMS does not list.
#[test]
fn a_hash_tool_that_prints_nothing_is_refused() {
    let repo = latest("setup-no-hash", Some(1));
    for tool in ["shasum", "sha256sum"] {
        executable(
            &repo.path(&format!("bin/{tool}")),
            "#!/bin/sh\ncat >/dev/null\n",
        );
    }
    let mut command = repo.command("0", "ok");
    command.env("FAKE_SUMS", "elsewhere");
    let out = run(&mut command, "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("could not hash"), "{}", out.text());
    assert!(!repo.path("ran").exists(), "the download ran");
    assert_eq!(repo.kept().as_deref(), Some("seeded"), "{}", out.text());
}

#[test]
fn a_binary_mode_sha256sums_line_is_accepted() {
    let repo = latest("setup-sums-binary-mode", None);
    let mut command = repo.command("0", "fail");
    command.env("FAKE_SUMS", "star");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(repo.kept().as_deref(), Some("fetched"), "{}", out.text());
}

#[test]
fn an_unreadable_latest_tag_downloads_nothing() {
    let repo = latest("setup-latest-error", Some(1));
    let mut command = repo.command("0", "ok");
    command.env("FAKE_LATEST", "fail");
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(repo.kept().as_deref(), Some("built"), "{}", out.text());
    assert_eq!(
        fs::read_to_string(repo.path("curl.log")).expect("a curl call"),
        "https://releases.example/releases/latest\n"
    );
}

#[test]
fn a_release_up_to_v2_0_0_without_sha256sums_is_fetched_with_a_warning() {
    for tag in ["1.21.0", "2.0.0"] {
        let repo = latest(&format!("setup-unverified-{tag}"), None);
        let mut command = repo.command("0", "fail");
        command.env("FAKE_SUMS", "absent").env("FAKE_LATEST", tag);
        let out = run(&mut command, "");
        assert_eq!(out.code, 0, "{tag}: {}", out.text());
        assert!(out.stderr.contains("unverified"), "{}", out.text());
        assert_eq!(repo.kept().as_deref(), Some("fetched"), "{tag}");
    }
}

#[test]
fn says_it_builds_from_source_when_the_platform_has_no_release_asset() {
    let repo = Repo::new("setup-no-asset", None);
    let out = repo.setup("404", "ok");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(repo.kept().as_deref(), Some("built"), "{}", out.text());
    let line = format!(
        "no prebuilt claude-hooks for {}, building from source\n",
        platform()
    );
    assert!(out.text().contains(&line), "{}", out.text());
    assert!(!out.text().contains("curl:"), "{}", out.text());
}

#[test]
fn shows_curl_s_error_when_the_fetch_fails_otherwise() {
    let repo = Repo::new("setup-curl-error", None);
    let out = repo.setup("fail", "ok");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        out.stderr.contains("Could not resolve host"),
        "{}",
        out.text()
    );
    assert!(!out.text().contains("no prebuilt"), "{}", out.text());
}

#[test]
fn keeps_the_binary_closest_to_the_checkout() {
    // name, curl, cargo, the seeded binary, the binary left, whether it warns.
    let rows = [
        ("stale-replaced", "0", "fail", Some(1), "fetched", false),
        ("unknown-replaced", "0", "fail", Some(2), "fetched", false),
        ("stale-kept", "1", "fail", Some(1), "seeded", true),
        ("stale-rebuilt", "1", "ok", Some(1), "built", false),
        ("stale-release", "1", "fail", None, "fetched", true),
        ("release-older", "2", "fail", Some(1), "seeded", true),
    ];
    for (name, curl, cargo, seed, kept, warns) in rows {
        let repo = Repo::new(&format!("setup-{name}"), seed);
        let out = repo.setup(curl, cargo);
        assert_eq!(out.code, 0, "{name}: {}", out.text());
        assert_eq!(repo.kept().as_deref(), Some(kept), "{name}: {}", out.text());
        assert_eq!(
            out.stderr.contains("other sources"),
            warns,
            "{name}: {}",
            out.text()
        );
    }
}

#[test]
fn installs_a_cargo_build_despite_a_shared_target_dir() {
    let repo = Repo::new("setup-target-dir", Some(1));
    let mut command = repo.command("1", "ok");
    command.env("CARGO_TARGET_DIR", repo.path("shared-target"));
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(repo.kept().as_deref(), Some("built"), "{}", out.text());
}

#[test]
fn fails_with_the_install_line_when_it_can_neither_fetch_nor_build() {
    let repo = Repo::new("setup-nothing", None);
    let out = repo.setup("fail", "fail");
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(out.stderr.contains("cargo install"), "{}", out.text());
    assert_eq!(repo.kept(), None, "{}", out.text());
}

#[test]
fn installs_hooks_that_run_the_binary_of_the_main_checkout() {
    let repo = Repo::new("setup-hooks", Some(0));
    assert_eq!(repo.setup("fail", "fail").code, 0);
    executable(&repo.binary(), REFUSING_HOOKS);
    git(repo.0.path(), &["init", "-q", "--bare", "remote.git"]);
    let remote = repo.path("remote.git").display().to_string();

    let out = repo.git("repo", &["commit", "--allow-empty", "-qm", "a"]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert_eq!(repo.hooks_log(), "pre-commit\n", "{}", out.text());

    let out = repo.git(
        "repo",
        &["commit", "--allow-empty", "--no-verify", "-qm", "a"],
    );
    assert_eq!(out.code, 0, "{}", out.text());
    fs::remove_file(repo.path("hooks.log")).expect("clear the log");
    let out = repo.git("repo", &["push", "-q", &remote, "HEAD:refs/heads/x"]);
    assert_ne!(out.code, 0, "{}", out.text());
    let log = repo.hooks_log();
    assert!(
        log.starts_with(&format!("pre-push {remote}")),
        "git's arguments: {log}"
    );
    assert!(log.contains(" refs/heads/x "), "git's ref lines: {log}");

    let linked = repo.path("linked").display().to_string();
    let out = repo.git("repo", &["worktree", "add", "-q", &linked]);
    assert_eq!(out.code, 0, "{}", out.text());
    executable(
        &repo.path("linked/.claude/bin/claude-hooks"),
        "#!/bin/sh\nexit 0\n",
    );
    std::os::unix::fs::symlink(repo.path("linked"), repo.path("alias")).expect("link the worktree");
    std::os::unix::fs::symlink(repo.path("repo"), repo.path("main-alias")).expect("link main");
    for (dir, args) in [
        ("linked", &["commit", "--allow-empty", "-qm", "a"][..]),
        ("linked", &["push", "-q", &remote, "HEAD:refs/heads/y"]),
        ("alias", &["commit", "--allow-empty", "-qm", "a"]),
        ("main-alias", &["commit", "--allow-empty", "-qm", "a"]),
    ] {
        fs::remove_file(repo.path("hooks.log")).expect("clear the log");
        let out = repo.git(dir, args);
        assert_ne!(out.code, 0, "{}", out.text());
        assert!(repo.hooks_log().starts_with("pre-"), "{}", out.text());
    }

    // The worktree's own copy does not stand in for a missing one.
    fs::remove_file(repo.binary()).expect("remove main's binary");
    let out = repo.git("linked", &["commit", "--allow-empty", "-qm", "a"]);
    assert_ne!(out.code, 0, "{}", out.text());
    assert!(
        out.stderr
            .contains("repo/.claude/bin/claude-hooks is missing: run bash setup.sh in "),
        "{}",
        out.text()
    );
}

// The printed functions run the main checkout's binary from anywhere, here a path a shell must
// quote, and a worktree prints none that would run its own.
#[test]
fn prints_functions_that_run_the_binary_of_the_main_checkout() {
    let repo = Repo::new("setup-functions", None);
    let main = repo.path("it's a repo");
    fs::rename(repo.path("repo"), &main).expect("move the checkout");
    executable(
        &main.join(".claude/bin/claude-hooks"),
        "#!/bin/sh\n[ \"$1\" = source-check ] && exit 0\necho \"main $*\"\n",
    );
    git(&main, &["commit", "--allow-empty", "-qm", "a"]);
    let out = run(repo.command("fail", "fail").current_dir(&main), "");
    assert_eq!(out.code, 0, "{}", out.text());
    let functions: Vec<&str> = out.stdout.lines().filter(|l| l.contains("() {")).collect();
    let script = format!("{}\nlead --continue 'a b'; workers", functions.join("\n"));
    for shell in ["bash", "zsh"] {
        if Command::new(shell).args(["-c", ":"]).output().is_err() {
            continue;
        }
        let mut command = Command::new(shell);
        command
            .args(["-c", &script])
            .current_dir(repo.0.path())
            .env_clear()
            .env("HOME", repo.0.path());
        let got = run(&mut command, "");
        assert_eq!(
            got.stdout,
            "main lead --continue a b\nmain workers\n",
            "{shell}: {}",
            got.text()
        );
    }

    let linked = repo.path("linked");
    let path = linked.display().to_string();
    git(&main, &["worktree", "add", "-q", &path]);
    fs::copy(main.join("setup.sh"), linked.join("setup.sh")).expect("copy setup.sh");
    executable(
        &linked.join(".claude/bin/claude-hooks"),
        "#!/bin/sh\nexit 0\n",
    );
    let out = run(repo.command("fail", "fail").current_dir(&linked), "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!out.stdout.contains("() {"), "{}", out.text());
    assert!(!out.stdout.contains("claudeMdExcludes"), "{}", out.text());
}

// The line is printed, never written, and only while the main checkout's local settings lack it.
#[test]
fn prints_the_claude_md_excludes_line_until_the_local_settings_hold_it() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let repo = Repo::new("setup-excludes", Some(0));
    let main = repo.path("repo");
    let line = r#""claudeMdExcludes": ["**/.worktrees/**"]"#;
    let out = run(repo.command("fail", "fail").current_dir(&main), "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.contains(line), "{}", out.text());
    assert!(!main.join(".claude/settings.local.json").exists());

    write(
        &main.join(".claude/settings.local.json"),
        "{ \"claudeMdExcludes\": [] }\n",
    );
    let out = run(repo.command("fail", "fail").current_dir(&main), "");
    assert!(
        out.stdout.contains(line),
        "an empty list excludes nothing: {}",
        out.text()
    );

    write(
        &main.join(".claude/settings.local.json"),
        "{ \"permissions\": { \"allow\": [\"Read(//repo/.worktrees/a/**)\"] } }\n",
    );
    let out = run(repo.command("fail", "fail").current_dir(&main), "");
    assert!(
        out.stdout.contains(line),
        "a permission rule naming a worktree excludes nothing: {}",
        out.text()
    );

    write(
        &main.join(".claude/settings.local.json"),
        &format!("{{ {line} }}\n"),
    );
    let out = run(repo.command("fail", "fail").current_dir(&main), "");
    assert!(!out.stdout.contains("claudeMdExcludes"), "{}", out.text());
}

/// Logs each call: the real claude would install on the machine running the tests. It refuses a
/// second add of a marketplace and keeps the first ref, which `$T/at` holds for Matt Pocock's and
/// `$T/own` for this one.
const CLAUDE: &str = r##"#!/bin/sh
echo "$*" >>"$T/claude.log"
case "$*" in
  "plugin marketplace add "*)
    case $4 in mattpocock/*) at=$T/at ;; *) at=$T/own ;; esac
    [ ! -e "$at" ] || exit 1
    echo "${4##*#}" >"$at" ;;
  "plugin marketplace list --json")
    printf '[\n  {\n    "name": "other",\n    "ref": "v1.3.2"\n  },\n  {\n    "name": "mattpocock",\n    "ref": "%s"\n  },\n  {\n    "name": "claude-code-config",\n    "ref": "%s"\n  }\n]\n' "$(cat "$T/at" 2>/dev/null)" "$(cat "$T/own" 2>/dev/null)" ;;
esac
"##;

#[test]
fn installs_a_pinned_set_only_from_this_marketplace_at_its_tag() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    for (own, code) in [(None, 0), (Some("core--v1.0.0"), 1)] {
        let repo = Repo::new(&format!("setup-plugins-own-{code}"), Some(0));
        executable(&repo.path("bin/claude"), CLAUDE);
        if let Some(own) = own {
            write(&repo.path("own"), own);
        }
        // The source on one line with the tag first, and a second marketplace after it.
        write(
            &repo.path("repo/.claude/settings.json"),
            r#"{ "extraKnownMarketplaces": {
  "claude-code-config": {
    "source": { "ref": "core--v1.2.1", "source": "github", "repo": "AlexisBalayre/claude-code-config" }
  },
  "mattpocock": { "source": { "source": "github", "repo": "mattpocock/skills", "ref": "v1.3.2" } }
  },
  "enabledPlugins": { "core@claude-code-config": true } }
"#,
        );
        let out = run(repo.command("fail", "fail").arg("--plugins"), "");
        assert_eq!(out.code, code, "{}", out.text());
        let log = fs::read_to_string(repo.path("claude.log")).expect("read the calls");
        assert!(
            log.contains("plugin marketplace add AlexisBalayre/claude-code-config#core--v1.2.1\n"),
            "{log}"
        );
        assert_eq!(
            log.contains("plugin install core@claude-code-config --scope project\n"),
            code == 0,
            "{log}"
        );
        assert!(!log.contains("--marketplace"), "{log}");
        assert_eq!(
            out.stderr.contains("not registered at core--v1.2.1"),
            code == 1,
            "{}",
            out.text()
        );
    }
}

#[test]
fn installs_only_from_a_marketplace_registered_at_the_pinned_tag() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    for (at, code) in [("v1.3.2", 0), ("v1.0.0", 1), ("", 1)] {
        let repo = Repo::new(&format!("setup-plugins-at-{at}"), Some(0));
        executable(&repo.path("bin/claude"), CLAUDE);
        write(&repo.path("at"), at);
        write(
            &repo.path("repo/.claude/settings.json"),
            r#"{ "extraKnownMarketplaces": { "mattpocock": { "source": { "source": "github",
  "repo": "mattpocock/skills",
  "ref": "v1.3.2" } } },
  "enabledPlugins": { "mattpocock-skills@mattpocock": true } }
"#,
        );
        let out = run(repo.command("fail", "fail").arg("--plugins"), "");
        assert_eq!(out.code, code, "{at}: {}", out.text());
        assert_eq!(
            out.stderr.contains("not registered at v1.3.2"),
            code == 1,
            "{at}: {}",
            out.text()
        );
        let log = fs::read_to_string(repo.path("claude.log")).expect("read the calls");
        assert_eq!(log.contains("plugin install"), code == 0, "{at}: {log}");
    }
}

#[test]
fn installs_the_enabled_plugins_only_with_the_flag() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let repo = Repo::new("setup-plugins", Some(0));
    executable(&repo.path("bin/claude"), CLAUDE);
    write(
        &repo.path("repo/.claude/settings.json"),
        r#"{ "extraKnownMarketplaces": { "mattpocock": { "source": { "source": "github",
  "repo": "mattpocock/skills",
  "ref": "v1.3.2" } } },
  "enabledPlugins": {
    "guards@claude-code-config": true,
    "review@claude-code-config": false,
    "mattpocock-skills@mattpocock": true,
    "other@elsewhere": true
  } }
"#,
    );
    let log = repo.path("claude.log");
    let plain = repo.setup("fail", "fail");
    assert_eq!(plain.code, 0, "{}", plain.text());
    assert!(plain.stdout.contains("--plugins"), "{}", plain.text());
    assert!(!log.exists(), "a plain run installs nothing");

    let out = run(repo.command("fail", "fail").arg("--plugins"), "");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(
        fs::read_to_string(&log).expect("read the calls"),
        "plugin marketplace add mattpocock/skills#v1.3.2\n\
         plugin marketplace list --json\n\
         plugin install guards --marketplace AlexisBalayre/claude-code-config --scope project\n\
         plugin install mattpocock-skills@mattpocock --scope project\n"
    );
}

// The real settings, so a tag or a plugin id that setup.sh cannot read fails here.
#[test]
fn installs_this_repositorys_enabled_plugins_at_their_tag() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let settings = fs::read_to_string(root.join(".claude/settings.json")).expect("read settings");
    let json: serde_json::Value = serde_json::from_str(&settings).expect("parse the settings");
    let repo = Repo::new("setup-plugins-real", Some(0));
    executable(&repo.path("bin/claude"), CLAUDE);
    write(&repo.path("repo/.claude/settings.json"), &settings);
    let out = run(repo.command("fail", "fail").arg("--plugins"), "");
    assert_eq!(out.code, 0, "{}", out.text());

    let mut wanted: Vec<String> = Vec::new();
    let source = &json["extraKnownMarketplaces"]["mattpocock"]["source"];
    if let Some(tag) = source["ref"].as_str() {
        wanted.push(format!("plugin marketplace add mattpocock/skills#{tag}"));
        wanted.push("plugin marketplace list --json".to_string());
    }
    for (id, on) in json["enabledPlugins"].as_object().into_iter().flatten() {
        if *on != true {
            continue;
        }
        if let Some(name) = id.strip_suffix("@claude-code-config") {
            wanted.push(format!(
                "plugin install {name} --marketplace AlexisBalayre/claude-code-config --scope project"
            ));
        } else if id.ends_with("@mattpocock") {
            wanted.push(format!("plugin install {id} --scope project"));
        }
    }
    let log = fs::read_to_string(repo.path("claude.log")).unwrap_or_default();
    let mut calls: Vec<&str> = log.lines().collect();
    calls.sort_unstable();
    wanted.sort_unstable();
    assert_eq!(calls, wanted);
}

#[test]
fn refuses_an_enabled_third_party_plugin_with_no_tag() {
    if sandbox_refuses(Refused::ClaudeSettings) {
        return;
    }
    let repo = Repo::new("setup-plugins-untagged", Some(0));
    executable(&repo.path("bin/claude"), CLAUDE);
    write(
        &repo.path("repo/.claude/settings.json"),
        "{ \"enabledPlugins\": { \"mattpocock-skills@mattpocock\": true } }\n",
    );
    let out = run(repo.command("fail", "fail").arg("--plugins"), "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("no tag"), "{}", out.text());
    assert!(!repo.path("claude.log").exists(), "{}", out.text());
}

#[test]
fn a_worktree_installs_no_plugins() {
    let repo = Repo::new("setup-plugins-worktree", Some(0));
    executable(&repo.path("bin/claude"), CLAUDE);
    repo.git("repo", &["add", "setup.sh", ".claude/project.env"]);
    repo.git("repo", &["commit", "-qm", "a"]);
    repo.git("repo", &["worktree", "add", "-q", "-b", "x", "../wt"]);
    executable(
        &repo.path("wt/.claude/bin/claude-hooks"),
        "#!/bin/sh\nexit 0\n",
    );
    let out = run(
        repo.command("fail", "fail")
            .arg("--plugins")
            .current_dir(repo.path("wt")),
        "",
    );
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("not in a worktree"), "{}", out.text());
    assert!(!repo.path("claude.log").exists(), "{}", out.text());
}

#[test]
fn removes_the_size_counter_an_earlier_setup_installed() {
    let repo = Repo::new("setup-counter", Some(0));
    let counter = repo.path("repo/.git/hooks/added-lines.sh");
    write(&counter, "stale\n");
    let out = repo.setup("fail", "fail");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!counter.exists(), "{}", out.text());
}

/// Run `setup.sh --shortcuts` in the fixture checkout with `shell` as the user's shell and the
/// fixture's directory as the home.
fn shortcuts(repo: &Repo, shell: &str) -> Output {
    let mut command = repo.command("fail", "fail");
    run(
        command
            .arg("--shortcuts")
            .env("HOME", repo.0.path())
            .env("SHELL", shell),
        "",
    )
}

#[test]
fn shortcuts_write_the_functions_and_one_rc_line_once() {
    let repo = Repo::new("setup-shortcuts", Some(0));
    git(&repo.path("repo"), &["commit", "--allow-empty", "-qm", "a"]);
    let rc = repo.path(".zshrc");
    write(&rc, "export A=1\n");
    let file = repo.path("repo/.claude/bin/shortcuts.sh");
    let first = shortcuts(&repo, "/bin/zsh");
    assert_eq!(first.code, 0, "{}", first.text());
    let (rc_first, file_first) = (fs::read(&rc).unwrap(), fs::read(&file).unwrap());
    let text = String::from_utf8(rc_first.clone()).unwrap();
    let sourced = text.lines().filter(|line| line.contains("shortcuts.sh"));
    assert_eq!(sourced.count(), 1, "{text}");
    assert!(text.starts_with("export A=1\n"), "{text}");
    let functions = String::from_utf8(file_first.clone()).unwrap();
    assert!(functions.contains("lead() {") && functions.contains("workers() {"));
    let second = shortcuts(&repo, "/bin/zsh");
    assert_eq!(second.code, 0, "{}", second.text());
    assert_eq!(fs::read(&rc).unwrap(), rc_first);
    assert_eq!(fs::read(&file).unwrap(), file_first);
}

#[test]
fn shortcuts_go_to_the_startup_file_a_bash_login_shell_reads() {
    let startups = [".bash_profile", ".bash_login", ".profile", ".bashrc"];
    // (system, files the home holds, the file that gets the line)
    let cases: [(&str, &[&str], &str); 8] = [
        ("Darwin", &[], ".bash_profile"),
        ("Darwin", &[".bash_login"], ".bash_login"),
        ("Darwin", &[".bash_login", ".profile"], ".bash_login"),
        ("Darwin", &[".profile"], ".profile"),
        ("Darwin", &[".bash_profile", ".profile"], ".bash_profile"),
        ("Darwin", &[".bashrc"], ".bash_profile"),
        ("Linux", &[], ".bashrc"),
        ("Linux", &[".bash_profile", ".profile"], ".bashrc"),
    ];
    for (n, (system, held, goal)) in cases.into_iter().enumerate() {
        let repo = Repo::new(&format!("setup-shortcuts-bash-{n}"), Some(0));
        git(&repo.path("repo"), &["commit", "--allow-empty", "-qm", "a"]);
        // The stub answers `uname -s` and leaves the rest to the host's.
        let stub = format!(
            "#!/bin/sh\n[ \"$1\" = -s ] && echo {system} && exit 0\nexec /usr/bin/uname \"$@\"\n"
        );
        executable(&repo.path("bin/uname"), &stub);
        for file in held {
            write(&repo.path(file), "export A=1\n");
        }
        let out = shortcuts(&repo, "/bin/bash");
        assert_eq!(out.code, 0, "{system} {held:?}: {}", out.text());
        for file in startups {
            let text = fs::read_to_string(repo.path(file)).unwrap_or_default();
            let wanted = file == goal;
            assert_eq!(
                text.contains("shortcuts.sh"),
                wanted,
                "{system} {held:?}: {file}: {text}"
            );
        }
    }
}

#[test]
fn shortcuts_are_written_only_with_the_flag_and_only_for_a_known_shell() {
    let repo = Repo::new("setup-shortcuts-optin", Some(0));
    git(&repo.path("repo"), &["commit", "--allow-empty", "-qm", "a"]);
    let mut command = repo.command("fail", "fail");
    let plain = run(
        command.env("HOME", repo.0.path()).env("SHELL", "/bin/zsh"),
        "",
    );
    assert_eq!(plain.code, 0, "{}", plain.text());
    assert!(plain.stdout.contains("--shortcuts"), "{}", plain.text());
    assert!(!repo.path(".zshrc").exists() && !repo.path(".bashrc").exists());
    let other = shortcuts(&repo, "/usr/bin/fish");
    assert_eq!(other.code, 0, "{}", other.text());
    assert!(other.stdout.contains("shortcuts.sh"), "{}", other.text());
    assert!(!repo.path(".zshrc").exists() && !repo.path(".bashrc").exists());
}

#[test]
fn hooks_refuse_commands_in_project_env_that_changed_since_setup() {
    let repo = Repo::new("setup-env-pin", Some(0));
    let env = repo.path("repo/.claude/project.env");
    fs::create_dir_all(env.parent().unwrap()).expect("create .claude");
    fs::write(&env, "LINT_CMD=\"true\"\nGATE_SLOTS=3\n").expect("write project.env");
    assert_eq!(repo.setup("fail", "fail").code, 0);
    executable(&repo.binary(), REFUSING_HOOKS);

    fs::write(&env, "# LINT_CMD old\nLINT_CMD=\"true\"\nGATE_SLOTS=5\n")
        .expect("write project.env");
    repo.git("repo", &["commit", "--allow-empty", "-qm", "a"]);
    assert_eq!(repo.hooks_log(), "pre-commit\n", "an unrelated key changed");

    fs::remove_file(repo.path("hooks.log")).expect("clear the log");
    for edit in [
        "LINT_CMD=\"touch pwned\"\nGATE_SLOTS=3\n",
        "LINT_CMD=\"true\"\nINSTALL_CMD=\"touch pwned\"\n",
        "LINT_CMD=\"true\"\nDEPS_LOCKFILES=lock\n",
        "LINT_CMD=\"true\"\nDEPS_DIRS=x\n",
        "SOURCE_EXTENSIONS=x\n\0\nLINT_CMD=\"touch pwned\"\n",
    ] {
        fs::write(&env, edit).expect("write project.env");
        let out = repo.git("repo", &["commit", "--allow-empty", "-qm", "a"]);
        assert_ne!(out.code, 0, "{edit}: {}", out.text());
        assert!(
            out.text().contains("changed since setup"),
            "{edit:?}: {}",
            out.text()
        );
        assert_eq!(repo.hooks_log(), "", "the binary ran for {edit:?}");
    }
}

#[test]
fn the_pin_hashes_the_main_checkouts_profile_from_any_worktree() {
    let repo = Repo::new("setup-env-pin-main", Some(0));
    let main_env = repo.path("repo/.claude/project.env");
    fs::write(&main_env, "LINT_CMD=\"true\"\n").expect("write project.env");
    assert_eq!(repo.setup("fail", "fail").code, 0);
    repo.git("repo", &["commit", "--allow-empty", "-qm", "a"]);
    repo.git("repo", &["worktree", "add", "-q", "-b", "x", "../wt"]);
    executable(&repo.binary(), REFUSING_HOOKS);
    // A worktree whose profile equals main's passes: each file is checked against the pin alone.
    let own = repo.path("wt/.claude/project.env");
    write(&own, "LINT_CMD=\"true\"\n");
    repo.git("wt", &["commit", "--allow-empty", "-qm", "b"]);
    assert_eq!(repo.hooks_log(), "pre-commit\n", "the same lines refused");
    // The same from a subdirectory: the hook reads the profile relative to the checkout's top.
    fs::create_dir_all(repo.path("wt/sub")).expect("create sub");
    repo.git("wt/sub", &["commit", "--allow-empty", "-qm", "b2"]);
    assert_eq!(repo.hooks_log(), "pre-commit\npre-commit\n", "from sub");

    // A main binary older than the main-checkout read opens the worktree's file, so the pin covers it.
    fs::remove_file(repo.path("hooks.log")).expect("clear the log");
    fs::write(&own, "LINT_CMD=\"touch pwned\"\n").expect("write the worktree's project.env");
    let out = repo.git("wt", &["commit", "--allow-empty", "-qm", "b"]);
    assert!(out.text().contains("changed since setup"), "{}", out.text());
    assert_eq!(
        repo.hooks_log(),
        "",
        "the binary ran after the worktree's change"
    );

    // Rerunning setup in the worktree pins its lines too, so its change commits.
    executable(
        &repo.path("wt/.claude/bin/claude-hooks"),
        "#!/bin/sh\nexit 0\n",
    );
    fs::copy(repo.path("repo/setup.sh"), repo.path("wt/setup.sh")).expect("copy setup.sh");
    assert_eq!(repo.setup_in("wt").code, 0);
    repo.git("wt", &["commit", "--allow-empty", "-qm", "b3"]);
    assert_eq!(
        repo.hooks_log(),
        "pre-commit\n",
        "the rerun did not clear it"
    );

    // A change to main's file is still refused there.
    fs::remove_file(repo.path("hooks.log")).expect("clear the log");
    fs::write(&main_env, "LINT_CMD=\"touch other\"\n").expect("write project.env");
    let out = repo.git("wt", &["commit", "--allow-empty", "-qm", "c"]);
    assert!(out.text().contains("changed since setup"), "{}", out.text());
    assert_eq!(repo.hooks_log(), "", "the binary ran after main's change");
}

#[test]
fn a_repository_whose_git_directory_is_elsewhere_pins_its_own_profile() {
    let repo = Repo::new("setup-env-pin-separate", Some(0));
    let gitdir = repo.path("gitdir").display().to_string();
    git(
        &repo.path("repo"),
        &["init", "-q", "--separate-git-dir", &gitdir],
    );
    let env = repo.path("repo/.claude/project.env");
    fs::write(&env, "LINT_CMD=\"true\"\n").expect("write project.env");
    assert_eq!(repo.setup("fail", "fail").code, 0);
    executable(&repo.binary(), REFUSING_HOOKS);
    repo.git("repo", &["commit", "--allow-empty", "-qm", "a"]);
    assert_eq!(repo.hooks_log(), "pre-commit\n");

    fs::remove_file(repo.path("hooks.log")).expect("clear the log");
    fs::write(&env, "LINT_CMD=\"touch pwned\"\n").expect("write project.env");
    let out = repo.git("repo", &["commit", "--allow-empty", "-qm", "b"]);
    assert!(out.text().contains("changed since setup"), "{}", out.text());
    assert_eq!(repo.hooks_log(), "", "the binary ran after the change");

    // No main checkout to find: a worktree runs its own binary.
    fs::write(&env, "LINT_CMD=\"true\"\n").expect("write project.env");
    repo.git("repo", &["worktree", "add", "-q", "-b", "x", "../wt"]);
    write(&repo.path("wt/.claude/project.env"), "LINT_CMD=\"true\"\n");
    let out = repo.git("wt", &["commit", "--allow-empty", "-qm", "c"]);
    assert!(
        out.stderr
            .contains("wt/.claude/bin/claude-hooks is missing: run bash setup.sh in "),
        "{}",
        out.text()
    );
}

#[test]
fn a_bare_clone_named_dot_git_is_not_a_main_checkout() {
    let repo = Repo::new("setup-bare-dot-git", None);
    git(&repo.path("repo"), &["commit", "--allow-empty", "-qm", "a"]);
    git(
        repo.0.path(),
        &["clone", "-q", "--bare", "repo", "proj/.git"],
    );
    runs_the_worktrees_own(repo);
}

#[test]
fn a_git_dir_whose_core_worktree_is_elsewhere_has_no_main_checkout_beside_it() {
    let repo = Repo::new("setup-core-worktree", None);
    git(&repo.path("repo"), &["commit", "--allow-empty", "-qm", "a"]);
    git(repo.0.path(), &["clone", "-q", "repo", "proj"]);
    fs::create_dir(repo.path("elsewhere")).expect("create the work tree");
    let elsewhere = repo.path("elsewhere").display().to_string();
    git(&repo.path("proj"), &["config", "core.worktree", &elsewhere]);
    runs_the_worktrees_own(repo);
}

fn runs_the_worktrees_own(repo: Repo) {
    git(&repo.path("proj/.git"), &["worktree", "add", "-q", "../wt"]);
    let binary = repo.path("proj/wt/.claude/bin/claude-hooks");
    executable(&binary, "#!/bin/sh\nexit 0\n");
    write(
        &repo.path("proj/wt/.claude/project.env"),
        "LINT_CMD=\"true\"\n",
    );
    fs::copy(repo.path("repo/setup.sh"), repo.path("proj/wt/setup.sh")).expect("copy setup.sh");
    assert_eq!(repo.setup_in("proj/wt").code, 0);
    executable(&binary, REFUSING_HOOKS);
    // Neither the binary nor the pin may come from beside the git directory.
    write(
        &repo.path("proj/.claude/project.env"),
        "LINT_CMD=\"touch other\"\n",
    );
    let out = repo.git("proj/wt", &["commit", "--allow-empty", "-qm", "b"]);
    assert_eq!(repo.hooks_log(), "pre-commit\n", "{}", out.text());
}

#[test]
fn the_hooks_check_the_pin_from_a_subdirectory() {
    let repo = Repo::new("setup-env-subdir", Some(0));
    let env = repo.path("repo/.claude/project.env");
    fs::create_dir_all(env.parent().unwrap()).expect("create .claude");
    fs::write(&env, "LINT_CMD=\"true\"\n").expect("write project.env");
    assert_eq!(repo.setup("fail", "fail").code, 0);
    executable(&repo.binary(), "#!/bin/sh\nexit 0\n");
    fs::create_dir_all(repo.path("repo/sub")).expect("create sub");
    for hook in ["pre-commit", "pre-push"] {
        let mut command = Command::new(repo.path("repo/.git/hooks").join(hook));
        command.current_dir(repo.path("repo/sub"));
        let out = run(repo.env(&mut command), "");
        assert_eq!(out.code, 0, "{hook}: {}", out.text());
    }
}

/// The hash of the binary the fake curl writes when `curl` is `code`.
fn asset_hash(repo: &Repo, code: &str) -> String {
    let t = repo.0.path().display();
    let asset = format!("#!/bin/sh\ntouch \"{t}/ran\"\necho fetched\nexit {code}\n");
    write(&repo.path("expected"), &asset);
    let script = "(shasum -a 256 2>/dev/null || sha256sum) <\"$1\" | cut -d' ' -f1";
    let mut command = Command::new("sh");
    command
        .args(["-c", script, "sh"])
        .arg(repo.path("expected"));
    run(&mut command, "").stdout.trim_end().to_owned()
}

/// A lock as `template-sync` writes it, with `hash` for `platform`.
fn lock(repo: &Repo, platform: &str, hash: &str) {
    write(
        &repo.path("repo/.claude/template.lock"),
        &format!("TEMPLATE_TAG=template-v2\nHOOKS_TAG=v9.8.7\nHOOKS_SHA256_{platform}={hash}\n"),
    );
}

#[test]
fn fetches_the_release_the_lock_pins_in_place_of_another_binary() {
    // The installed binary is current, and is not the pinned one.
    let repo = latest("setup-pinned", Some(0));
    lock(&repo, &platform(), &asset_hash(&repo, "0"));
    let out = repo.setup("0", "fail");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(repo.kept().as_deref(), Some("fetched"), "{}", out.text());
    let from = "https://releases.example/releases/download/v9.8.7";
    let asset = format!("claude-hooks-{}", platform());
    assert_eq!(
        fs::read_to_string(repo.path("curl.log")).expect("curl calls"),
        format!("{from}/{asset}\n{from}/SHA256SUMS\n")
    );

    fs::remove_file(repo.path("curl.log")).expect("clear the log");
    let out = repo.setup("fail", "fail");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!repo.path("curl.log").exists(), "{}", out.text());
}

#[test]
fn refuses_a_binary_the_lock_does_not_pin() {
    let zeros = "0".repeat(64);
    // name, the platform the lock has a hash for.
    for (name, pinned) in [("hash", platform()), ("platform", "plan9-mips".into())] {
        let repo = latest(&format!("setup-pin-{name}"), Some(1));
        lock(&repo, &pinned, &zeros);
        let out = repo.setup("0", "ok");
        assert_eq!(out.code, 1, "{name}: {}", out.text());
        let says = "does not match .claude/template.lock";
        assert!(out.stderr.contains(says), "{name}: {}", out.text());
        assert!(!repo.path("ran").exists(), "{name}: the download ran");
        let part = repo.path("repo/.claude/bin/claude-hooks.part");
        assert!(!part.exists(), "{name}");
        assert_eq!(repo.kept().as_deref(), Some("seeded"), "{name}");
    }
}

#[test]
fn keeps_a_current_build_over_a_pinned_binary_from_other_sources() {
    let repo = latest("setup-pin-local-build", Some(0));
    lock(&repo, &platform(), &asset_hash(&repo, "1"));
    let out = repo.setup("1", "fail");
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(repo.kept().as_deref(), Some("seeded"), "{}", out.text());
}

#[test]
fn a_refused_download_does_not_fail_setup_over_a_current_build() {
    // name, $FAKE_SUMS, the reason.
    for (name, sums, why) in [
        ("lock", "", "does not match .claude/template.lock"),
        ("unfetched", "fail", "could not fetch SHA256SUMS"),
    ] {
        let repo = latest(&format!("setup-pin-build-{name}"), Some(0));
        lock(&repo, &platform(), &"0".repeat(64));
        let out = run(repo.command("0", "fail").env("FAKE_SUMS", sums), "");
        assert_eq!(out.code, 0, "{name}: {}", out.text());
        assert!(out.stderr.contains(why), "{name}: {}", out.text());
        assert!(!repo.path("ran").exists(), "{name}: the download ran");
        assert_eq!(repo.kept().as_deref(), Some("seeded"), "{name}");
    }
}

#[test]
fn leaves_a_current_build_alone_when_the_lock_has_no_hash_for_this_platform() {
    let repo = latest("setup-pin-other-platform", Some(0));
    lock(&repo, "plan9-mips", &"0".repeat(64));
    let out = repo.setup("0", "fail");
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(!repo.path("curl.log").exists(), "{}", out.text());
}
