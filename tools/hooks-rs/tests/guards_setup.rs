mod common;
use common::{executable, find_on_path, git, TempDir};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SETUP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../plugins/guards/scripts/claude-hooks-setup"
);

fn asset() -> String {
    let sh = |flag: &str| {
        let out = Command::new("uname").arg(flag).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_lowercase()
    };
    format!("claude-hooks-{}-{}", sh("-s"), sh("-m"))
}

/// Logs its arguments and answers as `FAKE_GH` says: "old" has no attestation command,
/// "logged-out" no token, "refuse" fails the verification.
const GH: &str = r#"#!/bin/sh
echo "$@" >>"$0.log"
case "$FAKE_GH $*" in
  "old attestation verify --help" | "logged-out auth token"*) exit 1 ;;
  "refuse attestation verify "*--cert-identity*) exit 1 ;;
esac
"#;

/// The sha256 of `text`, by either tool the setup takes.
fn sha256(text: &str) -> String {
    use std::io::Write;
    let tool = |name: &str, args: &[&str]| {
        Command::new(name)
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
    };
    let mut child = tool("shasum", &["-a", "256"])
        .or_else(|_| tool("sha256sum", &[]))
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8(out.stdout).unwrap()[..64].to_owned()
}

/// A git project, a fake plugin (a PIN beside a copy of the script), a fake `gh` and a file://
/// release holding `payload` as the asset of tag v9.9.9, when given, with its SHA256SUMS.
struct World {
    dir: TempDir,
}

impl World {
    fn new(name: &str, payload: Option<&str>) -> World {
        let dir = TempDir::new(name);
        let root = dir.path();
        std::fs::create_dir_all(root.join("project")).unwrap();
        git(&root.join("project"), &["init", "-q"]);
        std::fs::create_dir_all(root.join("plugin/scripts")).unwrap();
        std::fs::copy(SETUP, root.join("plugin/scripts/claude-hooks-setup")).unwrap();
        std::fs::write(root.join("plugin/PIN"), "v9.9.9\n").unwrap();
        executable(&root.join("bin/gh"), GH);
        let world = World { dir };
        if let Some(payload) = payload {
            world.publish("v9.9.9", payload);
        }
        world
    }

    /// Serve `payload` as this platform's asset of `tag`, listed in its SHA256SUMS.
    fn publish(&self, tag: &str, payload: &str) {
        let release = self.dir.path().join("release").join(tag);
        std::fs::create_dir_all(&release).unwrap();
        std::fs::write(release.join(asset()), payload).unwrap();
        let line = format!("{}  {}\n", sha256(payload), asset());
        std::fs::write(release.join("SHA256SUMS"), line).unwrap();
    }

    /// Serve `payload` as `tag`'s asset with no SHA256SUMS, and pin that tag.
    fn publish_unlisted(&self, tag: &str, payload: &str) {
        self.publish(tag, payload);
        let release = self.dir.path().join("release").join(tag);
        std::fs::remove_file(release.join("SHA256SUMS")).unwrap();
        std::fs::write(self.dir.path().join("plugin/PIN"), format!("{tag}\n")).unwrap();
    }

    /// What the fake `gh` was called with.
    fn gh_log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("bin/gh.log")).unwrap_or_default()
    }

    /// An installed binary and tag from an earlier run, which a refusal must leave.
    fn seed(&self) {
        let bin = self.project().join(".claude/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude-hooks"), "old\n").unwrap();
        std::fs::write(bin.join("claude-hooks.tag"), "v1.0.0\n").unwrap();
    }

    fn assert_refused(&self, out: &Output, why: &str) {
        assert!(!out.status.success(), "{}", stderr(out));
        assert!(stderr(out).contains(why), "{}", stderr(out));
        let kept = self.read(".claude/bin/claude-hooks");
        assert_eq!(kept.as_deref(), Some("old\n"));
        let tag = self.read(".claude/bin/claude-hooks.tag");
        assert_eq!(tag.as_deref(), Some("v1.0.0\n"));
        let part = self.project().join(".claude/bin/claude-hooks.part");
        assert!(!part.exists());
        assert!(!self.project().join("ran").exists(), "the download ran");
        assert!(!self.project().join(".git/hooks/pre-commit").exists());
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    /// The script under the isolation `common` gives git: no inherited environment and no user
    /// or system git config.
    fn command(&self, path: &std::ffi::OsStr) -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .arg(self.dir.path().join("plugin/scripts/claude-hooks-setup"))
            .current_dir(self.project())
            .env_clear()
            .env("PATH", path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        command
    }

    fn command_from_release(&self) -> Command {
        self.command_from_release_with_path(&std::env::var_os("PATH").unwrap_or_default())
    }

    /// The fakes' folder goes first, so no run meets the real `gh`.
    fn command_from_release_with_path(&self, path: &std::ffi::OsStr) -> Command {
        let fakes = std::iter::once(self.dir.path().join("bin"));
        let path = std::env::join_paths(fakes.chain(std::env::split_paths(path))).unwrap();
        let mut command = self.command(&path);
        command.env(
            "HOOKS_RELEASE_URL",
            format!("file://{}", self.dir.path().join("release").display()),
        );
        command
    }

    fn setup(&self) -> Output {
        self.command_from_release().output().unwrap()
    }

    /// The setup run from another checkout of the same repository.
    fn setup_in(&self, dir: &std::path::Path) -> Output {
        self.command_from_release()
            .current_dir(dir)
            .output()
            .unwrap()
    }

    fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.project().join(rel)).ok()
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_fresh_install_fetches_the_binary_writes_the_tag_and_the_git_hooks() {
    let world = World::new("setup-fresh", Some("#!/bin/sh\nexit 0\n"));
    let out = world.setup();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        world.read(".claude/bin/claude-hooks").as_deref(),
        Some("#!/bin/sh\nexit 0\n")
    );
    assert_eq!(
        world.read(".claude/bin/claude-hooks.tag").as_deref(),
        Some("v9.9.9\n")
    );
    assert!(!world
        .project()
        .join(".claude/bin/claude-hooks.part")
        .exists());
    let executable = |rel: &str| {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(world.project().join(rel))
            .unwrap()
            .permissions()
            .mode();
        mode & 0o111 == 0o111
    };
    assert!(executable(".claude/bin/claude-hooks"));
    for hook in ["pre-commit", "pre-push"] {
        assert!(executable(&format!(".git/hooks/{hook}")), "{hook}");
        let text = world.read(&format!(".git/hooks/{hook}")).unwrap();
        assert!(
            text.contains("# Installed by claude-hooks-setup."),
            "{text}"
        );
        assert!(text.contains(&format!("{hook} \"$@\"")), "{text}");
    }
}

#[test]
fn a_rerun_replaces_its_own_hooks_and_leaves_a_foreign_one_alone() {
    let world = World::new("setup-rerun", Some("new\n"));
    let hooks = world.project().join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\necho mine\n").unwrap();
    let first = world.setup();
    assert!(first.status.success(), "{}", stderr(&first));
    assert_eq!(
        world.read(".git/hooks/pre-commit").as_deref(),
        Some("#!/bin/sh\necho mine\n")
    );
    assert!(
        stderr(&first).contains("pre-commit is not ours"),
        "{}",
        stderr(&first)
    );
    let ours = world.read(".git/hooks/pre-push").unwrap();
    assert!(world.setup().status.success());
    assert_eq!(world.read(".git/hooks/pre-push").unwrap(), ours);
}

#[test]
fn a_missing_asset_keeps_the_old_binary_and_tag() {
    let world = World::new("setup-missing", None);
    let bin = world.project().join(".claude/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("claude-hooks"), "old\n").unwrap();
    std::fs::write(bin.join("claude-hooks.tag"), "v1.0.0\n").unwrap();
    let out = world.setup();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("unchanged"), "{}", stderr(&out));
    assert_eq!(
        world.read(".claude/bin/claude-hooks").as_deref(),
        Some("old\n")
    );
    assert_eq!(
        world.read(".claude/bin/claude-hooks.tag").as_deref(),
        Some("v1.0.0\n")
    );
    assert!(!bin.join("claude-hooks.part").exists());
}

#[test]
fn a_symlinked_bin_directory_is_refused() {
    let world = World::new("setup-symlink", Some("x\n"));
    let elsewhere = world.dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(world.project().join(".claude")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, world.project().join(".claude/bin")).unwrap();
    let out = world.setup();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("symlink"), "{}", stderr(&out));
    assert!(!Path::new(&elsewhere.join("claude-hooks")).exists());
}

#[test]
fn the_git_hooks_go_where_core_hooks_path_points_inside_the_git_dir() {
    let world = World::new("setup-hooks-path", Some("x\n"));
    git(
        &world.project(),
        &["config", "core.hooksPath", ".git/custom-hooks"],
    );
    let out = world.setup();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(world.read(".git/custom-hooks/pre-commit").is_some());
    assert!(world.read(".git/hooks/pre-commit").is_none());
}

#[test]
fn a_hooks_path_outside_the_git_dir_is_refused_after_the_binary_is_installed() {
    let world = World::new("setup-hooks-outside", Some("x\n"));
    let outside = world.dir.path().join("outside-hooks");
    let global = world.dir.path().join("gitconfig");
    std::fs::write(
        &global,
        format!("[core]\n\thooksPath = {}\n", outside.display()),
    )
    .unwrap();
    let out = world
        .command_from_release()
        .env("GIT_CONFIG_GLOBAL", &global)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains(&outside.display().to_string()), "{err}");
    assert!(
        err.contains("pre-commit") && err.contains("pre-push"),
        "{err}"
    );
    assert_eq!(
        world.read(".claude/bin/claude-hooks").as_deref(),
        Some("x\n")
    );
    assert!(!outside.exists());
}

#[test]
fn a_hooks_path_in_the_work_tree_is_refused_too() {
    let world = World::new("setup-hooks-worktree", Some("x\n"));
    git(&world.project(), &["config", "core.hooksPath", ".husky/_"]);
    let out = world.setup();
    assert!(!out.status.success());
    assert!(world.read(".husky/_/pre-commit").is_none());
}

#[test]
fn a_run_below_the_git_root_is_refused() {
    let world = World::new("setup-subdir", Some("x\n"));
    std::fs::create_dir_all(world.project().join("sub")).unwrap();
    let out = world
        .command_from_release()
        .current_dir(world.project().join("sub"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("git root"), "{}", stderr(&out));
    assert!(!world.project().join("sub/.claude").exists());
    assert!(!world.project().join(".claude").exists());
}

#[test]
fn a_pin_with_a_path_in_it_is_refused() {
    let world = World::new("setup-odd-pin", Some("x\n"));
    std::fs::write(world.dir.path().join("plugin/PIN"), "v1.0.0/../x\n").unwrap();
    let out = world.setup();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("odd characters"), "{}", stderr(&out));
}

#[test]
fn a_linked_project_path_still_installs_into_the_default_hooks_dir() {
    let world = World::new("setup-linked", Some("x\n"));
    let link = world.dir.path().join("linked-project");
    std::os::unix::fs::symlink(world.project(), &link).unwrap();
    let out = world
        .command_from_release()
        .current_dir(&link)
        .env("PWD", &link)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(world.read(".git/hooks/pre-commit").is_some());
}

#[test]
fn a_binary_sha256sums_does_not_list_is_refused_and_never_run() {
    let other_hash = format!("{}  {}\n", "0".repeat(64), asset());
    let other_name = format!("{}  claude-hooks-plan9-mips\n", sha256(MARKING));
    for (name, sums) in [("hash", other_hash), ("name", other_name)] {
        let world = World::new(&format!("setup-unlisted-{name}"), Some(MARKING));
        world.seed();
        let release = world.dir.path().join("release/v9.9.9");
        std::fs::write(release.join("SHA256SUMS"), sums).unwrap();
        let out = world.setup();
        world.assert_refused(&out, "does not match SHA256SUMS");
        assert_eq!(world.gh_log(), "", "{name}");
    }
}

#[test]
fn a_release_up_to_v2_0_0_without_sha256sums_passes_with_a_warning() {
    for tag in ["v1.0.0", "v1.21.0", "v2.0.0"] {
        let world = World::new(&format!("setup-old-{tag}"), None);
        world.publish_unlisted(tag, GOOD);
        let out = world.setup();
        assert!(out.status.success(), "{tag}: {}", stderr(&out));
        assert!(stderr(&out).contains("unverified"), "{}", stderr(&out));
        let kept = world.read(".claude/bin/claude-hooks");
        assert_eq!(kept.as_deref(), Some(GOOD));
        assert_eq!(world.gh_log(), "", "{tag}");
    }
}

#[test]
fn a_later_release_without_sha256sums_is_refused() {
    for tag in ["v2.0.1", "v2.1.0", "v10.0.0"] {
        let world = World::new(&format!("setup-new-{tag}"), None);
        world.publish_unlisted(tag, MARKING);
        world.seed();
        let out = world.setup();
        world.assert_refused(&out, "has no SHA256SUMS");
    }
}

#[test]
fn a_sha256sums_that_cannot_be_fetched_is_refused_not_skipped() {
    let world = World::new("setup-sums-error", None);
    world.publish_unlisted("v2.0.0", MARKING);
    world.seed();
    let curl = format!(
        "#!/bin/sh\ncase \"$*\" in *SHA256SUMS) echo 'curl: (6) no host' >&2; exit 6 ;; esac\nexec {} \"$@\"\n",
        find_on_path("curl").display()
    );
    executable(&world.dir.path().join("bin/curl"), &curl);
    let out = world.setup();
    world.assert_refused(&out, "could not fetch SHA256SUMS");
}

#[test]
fn gh_verifies_the_download_against_the_release_workflow_on_main() {
    let world = World::new("setup-attested", Some(GOOD));
    let out = world.setup();
    assert!(out.status.success(), "{}", stderr(&out));
    let log = world.gh_log();
    let call = "attestation verify .claude/bin/claude-hooks.part --repo AlexisBalayre/claude-code-config --cert-identity https://github.com/AlexisBalayre/claude-code-config/.github/workflows/release.yml@refs/heads/main\n";
    assert!(log.contains(call), "{log}");
}

#[test]
fn a_failed_attestation_is_refused_and_the_binary_never_run() {
    let world = World::new("setup-attest-refused", Some(MARKING));
    world.seed();
    let out = world
        .command_from_release()
        .env("FAKE_GH", "refuse")
        .output()
        .unwrap();
    world.assert_refused(&out, "no attestation");
}

#[test]
fn a_gh_that_cannot_verify_leaves_the_checksum_alone_with_a_warning() {
    for fake in ["old", "logged-out"] {
        let world = World::new(&format!("setup-gh-{fake}"), Some(GOOD));
        let out = world
            .command_from_release()
            .env("FAKE_GH", fake)
            .output()
            .unwrap();
        assert!(out.status.success(), "{fake}: {}", stderr(&out));
        assert!(stderr(&out).contains("checksum alone"), "{}", stderr(&out));
        assert!(!world.gh_log().contains("--cert-identity"), "{fake}");
    }
}

#[test]
fn without_gh_the_checksum_alone_applies() {
    let world = World::new("setup-no-gh", Some(GOOD));
    let tools = world.dir.path().join("tools");
    let hash = ["shasum", "sha256sum"]
        .into_iter()
        .find(|tool| Command::new(tool).arg("--version").output().is_ok())
        .unwrap();
    for tool in [
        "id", "dirname", "cat", "git", "uname", "tr", "mkdir", "curl", "cut", "awk", "chmod", "mv",
        "rm", "grep", hash,
    ] {
        let real = find_on_path(tool);
        let wrapper = format!("#!/bin/sh\nexec {} \"$@\"\n", real.display());
        executable(&tools.join(tool), &wrapper);
    }
    let release = world.dir.path().join("release");
    let out = world
        .command(tools.as_os_str())
        .env("HOOKS_RELEASE_URL", format!("file://{}", release.display()))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!stderr(&out).contains("checksum alone"), "{}", stderr(&out));
}

#[test]
fn a_binary_mode_sha256sums_line_is_accepted() {
    let world = World::new("setup-sums-binary-mode", Some(GOOD));
    let line = format!("{} *{}\n", sha256(GOOD), asset());
    std::fs::write(world.dir.path().join("release/v9.9.9/SHA256SUMS"), line).unwrap();
    let out = world.setup();
    assert!(out.status.success(), "{}", stderr(&out));
}

#[test]
fn an_https_404_for_sha256sums_reads_as_absent() {
    let world = World::new("setup-sums-404", None);
    world.publish_unlisted("v2.0.0", GOOD);
    let curl = format!(
        "#!/bin/sh\ncase \"$*\" in *SHA256SUMS) echo 'curl: (22) The requested URL returned error: 404' >&2; exit 22 ;; esac\nexec {} \"$@\"\n",
        find_on_path("curl").display()
    );
    executable(&world.dir.path().join("bin/curl"), &curl);
    let out = world.setup();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).contains("unverified"), "{}", stderr(&out));
}

#[test]
fn the_default_sha256sums_fetch_is_limited_to_https_too() {
    let world = World::new("setup-https-sums", None);
    let log = world.dir.path().join("curl-args");
    let curl = format!(
        "#!/bin/sh\ncase \"$*\" in *SHA256SUMS) echo \"$@\" >{}; exit 6 ;; esac\nwhile [ \"$1\" != -o ]; do shift; done\necho x >\"$2\"\n",
        log.display()
    );
    executable(&world.dir.path().join("bin/curl"), &curl);
    let fakes = world.dir.path().join("bin");
    let mut path = fakes.into_os_string();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    let out = world.command(&path).output().unwrap();
    assert!(!out.status.success());
    let args = std::fs::read_to_string(&log).unwrap();
    assert!(args.contains("--proto =https --tlsv1.2"), "{args}");
}

const GOOD: &str = "#!/bin/sh\nexit 0\n";
const OTHER: &str = "#!/bin/sh\nexit 0\n# another binary\n";

/// A generated git hook, run in the project with `args`.
fn run_named_hook(world: &World, hook: &str, args: &[&str]) -> Output {
    Command::new(world.project().join(".git/hooks").join(hook))
        .args(args)
        .current_dir(world.project())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

fn run_hook(world: &World) -> Output {
    run_named_hook(world, "pre-commit", &[])
}

fn no_temp_copy_is_left(world: &World) {
    let left: Vec<_> = std::fs::read_dir(world.project().join(".git"))
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("claude-hooks.run.")
        })
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn the_git_hooks_run_the_binary_that_setup_installed() {
    let world = World::new("setup-hash-ok", Some(GOOD));
    assert!(world.setup().status.success());
    let out = run_hook(&world);
    assert!(out.status.success(), "{}", stderr(&out));
    no_temp_copy_is_left(&world);
}

#[test]
fn the_git_hooks_refuse_a_swapped_binary() {
    let world = World::new("setup-hash-swapped", Some(GOOD));
    assert!(world.setup().status.success());
    std::fs::write(world.project().join(".claude/bin/claude-hooks"), OTHER).unwrap();
    for hook in ["pre-commit", "pre-push"] {
        let out = run_named_hook(&world, hook, &[]);
        assert!(!out.status.success(), "{hook}");
        assert!(
            stderr(&out).contains("not the binary claude-hooks-setup installed"),
            "{}",
            stderr(&out)
        );
    }
    no_temp_copy_is_left(&world);
}

#[test]
fn the_git_hooks_pass_on_the_binarys_exit_code_and_arguments() {
    let world = World::new(
        "setup-hash-exit",
        Some("#!/bin/sh\necho \"$@\" >&2\nexit 7\n"),
    );
    assert!(world.setup().status.success());
    for hook in ["pre-commit", "pre-push"] {
        let out = run_named_hook(&world, hook, &["extra"]);
        assert_eq!(out.status.code(), Some(7), "{hook}");
        assert!(
            stderr(&out).contains(&format!("{hook} extra")),
            "{}",
            stderr(&out)
        );
    }
    no_temp_copy_is_left(&world);
}

#[test]
fn the_git_hooks_run_a_copy_not_the_installed_path() {
    let world = World::new(
        "setup-hash-copy",
        Some("#!/bin/sh\necho \"$0\" >&2\nexit 0\n"),
    );
    assert!(world.setup().status.success());
    let out = run_hook(&world);
    assert!(out.status.success(), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("/.git/claude-hooks.run."), "{err}");
    assert!(!err.contains(".claude/bin/claude-hooks"), "{err}");
    no_temp_copy_is_left(&world);
}

#[test]
fn the_git_hooks_say_so_when_the_binary_is_missing() {
    let world = World::new("setup-hash-missing", Some(GOOD));
    assert!(world.setup().status.success());
    std::fs::remove_file(world.project().join(".claude/bin/claude-hooks")).unwrap();
    let out = run_hook(&world);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("is missing"), "{}", stderr(&out));
    no_temp_copy_is_left(&world);
}

#[test]
fn setup_refuses_without_a_hash_tool_before_it_writes_anything() {
    let world = World::new("setup-no-hash", Some(GOOD));
    let tools = world.dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    for tool in ["id", "dirname", "cat"] {
        std::os::unix::fs::symlink(find_on_path(tool), tools.join(tool)).unwrap();
    }
    let out = world
        .command_from_release_with_path(tools.as_os_str())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("neither shasum nor sha256sum"),
        "{}",
        stderr(&out)
    );
    assert!(!world.project().join(".claude").exists());
}

#[test]
fn setup_refuses_when_the_hash_tool_prints_nothing() {
    let world = World::new("setup-empty-hash", Some(GOOD));
    let fake = world.dir.path().join("fakebin");
    std::fs::create_dir_all(&fake).unwrap();
    let shasum = fake.join("shasum");
    std::fs::write(&shasum, "#!/bin/sh\nexit 1\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&shasum, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut path = std::ffi::OsString::from(&fake);
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    let out = world
        .command_from_release_with_path(&path)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("could not hash"), "{}", stderr(&out));
    assert!(world.read(".git/hooks/pre-commit").is_none());
}

#[test]
fn the_git_hooks_refuse_a_symlinked_bin_to_a_different_binary() {
    let world = World::new("setup-hash-linked-bin", Some(GOOD));
    assert!(world.setup().status.success());
    let claude = world.project().join(".claude");
    std::fs::create_dir_all(claude.join("real")).unwrap();
    std::fs::write(claude.join("real/claude-hooks"), OTHER).unwrap();
    std::fs::remove_dir_all(claude.join("bin")).unwrap();
    std::os::unix::fs::symlink("real", claude.join("bin")).unwrap();
    let out = run_hook(&world);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("not the binary claude-hooks-setup installed"),
        "{}",
        stderr(&out)
    );
    no_temp_copy_is_left(&world);
}

#[test]
fn a_setup_rerun_after_a_new_download_pins_the_new_binary() {
    let world = World::new("setup-hash-rerun", Some(GOOD));
    assert!(world.setup().status.success());
    world.publish("v9.9.9", OTHER);
    assert!(world.setup().status.success());
    assert_eq!(
        world.read(".claude/bin/claude-hooks").as_deref(),
        Some(OTHER)
    );
    let out = run_hook(&world);
    assert!(out.status.success(), "{}", stderr(&out));
}

#[test]
fn the_default_download_is_limited_to_https() {
    let world = World::new("setup-https", None);
    let fake = world.dir.path().join("fakebin");
    std::fs::create_dir_all(&fake).unwrap();
    let log = world.dir.path().join("curl-args");
    let curl = fake.join("curl");
    std::fs::write(
        &curl,
        format!("#!/bin/sh\necho \"$@\" >{}\nexit 22\n", log.display()),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut path = std::ffi::OsString::from(&fake);
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    let out = world.command(&path).output().unwrap();
    assert!(!out.status.success());
    let args = std::fs::read_to_string(&log).unwrap();
    assert!(args.contains("--proto =https"), "{args}");
    assert!(args.contains("--tlsv1.2"), "{args}");
    assert!(args.contains("https://github.com/"), "{args}");
}

#[test]
fn a_pin_that_is_not_a_tag_is_refused() {
    let world = World::new("setup-bad-pin", Some("x\n"));
    std::fs::write(world.dir.path().join("plugin/PIN"), "main\n").unwrap();
    let out = world.setup();
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("not a release tag"),
        "{}",
        stderr(&out)
    );
}

const MARKING: &str = "#!/bin/sh\ntouch ran\n";

fn with_env(world: &World, text: &str) {
    std::fs::create_dir_all(world.project().join(".claude")).unwrap();
    std::fs::write(world.project().join(".claude/project.env"), text).unwrap();
}

#[test]
fn a_fresh_setup_still_runs_the_binary_with_the_commands_in_project_env() {
    let world = World::new("setup-env-fresh", Some(MARKING));
    with_env(&world, "LINT_CMD=\"true\"\nINSTALL_CMD=\"true\"\n");
    assert!(world.setup().status.success());
    let out = run_hook(&world);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(world.project().join("ran").exists());
}

#[test]
fn the_git_hooks_refuse_a_project_env_whose_commands_changed_since_setup() {
    for (name, edit) in [
        ("lint", "LINT_CMD=\"touch pwned\"\nINSTALL_CMD=\"true\"\n"),
        (
            "install",
            "LINT_CMD=\"true\"\nINSTALL_CMD=\"touch pwned\"\n",
        ),
        (
            "lockfiles",
            "LINT_CMD=\"true\"\nINSTALL_CMD=\"true\"\nDEPS_LOCKFILES=lock\n",
        ),
        (
            "added",
            "LINT_CMD=\"true\"\nINSTALL_CMD=\"true\"\nDEPS_DIRS=x\n",
        ),
    ] {
        let world = World::new(&format!("setup-env-{name}"), Some(MARKING));
        with_env(&world, "LINT_CMD=\"true\"\nINSTALL_CMD=\"true\"\n");
        assert!(world.setup().status.success());
        with_env(&world, edit);
        for hook in ["pre-commit", "pre-push"] {
            let out = run_named_hook(&world, hook, &[]);
            assert!(!out.status.success(), "{name} {hook}");
            assert!(
                stderr(&out).contains("changed since claude-hooks-setup"),
                "{}",
                stderr(&out)
            );
        }
        assert!(
            !world.project().join("ran").exists(),
            "{name}: the binary ran"
        );
    }
}

#[test]
fn a_change_to_another_key_or_a_comment_is_not_refused() {
    let world = World::new("setup-env-other", Some(MARKING));
    with_env(&world, "LINT_CMD=\"true\"\nGATE_SLOTS=3\n");
    assert!(world.setup().status.success());
    with_env(
        &world,
        "# LINT_CMD was here\nLINT_CMD=\"true\"\nGATE_SLOTS=5\n",
    );
    let out = run_hook(&world);
    assert!(out.status.success(), "{}", stderr(&out));
}

#[test]
fn a_file_added_after_setup_is_refused_even_with_a_nul_byte_in_it() {
    let world = World::new("setup-env-nul", Some(MARKING));
    assert!(world.setup().status.success());
    with_env(
        &world,
        "SOURCE_EXTENSIONS=\"txt\"\n\0\nLINT_CMD=\"touch pwned\"\n",
    );
    let out = run_hook(&world);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("changed since claude-hooks-setup"),
        "{}",
        stderr(&out)
    );
    assert!(!world.project().join("ran").exists());
}

#[test]
fn the_pin_hashes_the_main_checkouts_profile_from_any_worktree() {
    let world = World::new("setup-env-main", Some(MARKING));
    with_env(&world, "LINT_CMD=\"true\"\n");
    assert!(world.setup().status.success());
    let project = world.project();
    git(&project, &["commit", "--allow-empty", "-qm", "a"]);
    let wt = world.dir.path().join("wt");
    git(&project, &["worktree", "add", "-q", "-b", "x", "../wt"]);
    std::fs::create_dir_all(wt.join(".claude/bin")).unwrap();
    std::fs::copy(
        project.join(".claude/bin/claude-hooks"),
        wt.join(".claude/bin/claude-hooks"),
    )
    .unwrap();
    let _ = std::fs::remove_file(project.join("ran"));
    let hook = |name: &str| {
        Command::new(project.join(".git/hooks").join(name))
            .current_dir(&wt)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    // A worktree whose profile equals main's passes: each file is checked against the pin alone.
    let own = wt.join(".claude/project.env");
    std::fs::write(&own, "LINT_CMD=\"true\"\n").unwrap();
    let out = hook("pre-commit");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(wt.join("ran").exists());
    std::fs::remove_file(wt.join("ran")).unwrap();
    // The same from a subdirectory: the hook reads the profile relative to the checkout's top.
    std::fs::create_dir_all(wt.join("sub")).unwrap();
    let out = Command::new(project.join(".git/hooks/pre-commit"))
        .current_dir(wt.join("sub"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "from sub: {}", stderr(&out));
    assert!(wt.join("sub/ran").exists());

    // The released binary reads the worktree's own copy, so the pin covers it too.
    std::fs::write(&own, "LINT_CMD=\"touch pwned\"\n").unwrap();
    let out = hook("pre-commit");
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("changed since claude-hooks-setup"),
        "{}",
        stderr(&out)
    );
    assert!(!wt.join("ran").exists(), "the binary ran");

    // Rerunning the setup in the worktree pins its lines too, so its change commits.
    let out = world.setup_in(&wt);
    assert!(out.status.success(), "{}", stderr(&out));
    let out = hook("pre-commit");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(wt.join("ran").exists());
    std::fs::remove_file(wt.join("ran")).unwrap();

    // A change to main's file is still refused there.
    with_env(&world, "LINT_CMD=\"touch other\"\n");
    for name in ["pre-commit", "pre-push"] {
        let out = hook(name);
        assert!(!out.status.success(), "{name}");
        assert!(
            stderr(&out).contains("changed since claude-hooks-setup"),
            "{}",
            stderr(&out)
        );
    }
    assert!(!wt.join("ran").exists(), "the binary ran");
}

#[test]
fn a_repository_whose_git_directory_is_elsewhere_pins_its_own_profile() {
    let world = World::new("setup-env-separate", Some(MARKING));
    let project = world.project();
    let gitdir = world.dir.path().join("gitdir");
    git(
        &project,
        &["init", "-q", "--separate-git-dir", gitdir.to_str().unwrap()],
    );
    with_env(&world, "LINT_CMD=\"true\"\n");
    assert!(world.setup().status.success());
    let hook = || {
        Command::new(gitdir.join("hooks/pre-commit"))
            .current_dir(&project)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    let out = hook();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(project.join("ran").exists());

    std::fs::remove_file(project.join("ran")).unwrap();
    with_env(&world, "LINT_CMD=\"touch pwned\"\n");
    let out = hook();
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("changed since claude-hooks-setup"),
        "{}",
        stderr(&out)
    );
    assert!(!project.join("ran").exists(), "the binary ran");
}

#[test]
fn a_bare_clone_named_dot_git_is_not_a_main_checkout() {
    let world = World::new("setup-env-bare-dot-git", Some(MARKING));
    git(&world.project(), &["commit", "--allow-empty", "-qm", "a"]);
    let root = world.dir.path();
    git(root, &["clone", "-q", "--bare", "project", "proj/.git"]);
    pins_the_worktrees_own(&world);
}

#[test]
fn a_git_dir_whose_core_worktree_is_elsewhere_has_no_main_checkout_beside_it() {
    let world = World::new("setup-env-core-worktree", Some(MARKING));
    git(&world.project(), &["commit", "--allow-empty", "-qm", "a"]);
    let root = world.dir.path();
    git(root, &["clone", "-q", "project", "proj"]);
    let elsewhere = world.project().display().to_string();
    git(&root.join("proj"), &["config", "core.worktree", &elsewhere]);
    pins_the_worktrees_own(&world);
}

fn pins_the_worktrees_own(world: &World) {
    let root = world.dir.path();
    git(&root.join("proj/.git"), &["worktree", "add", "-q", "../wt"]);
    let wt = root.join("proj/wt");
    std::fs::create_dir_all(wt.join(".claude")).unwrap();
    std::fs::write(wt.join(".claude/project.env"), "LINT_CMD=\"true\"\n").unwrap();
    let out = world.setup_in(&wt);
    assert!(out.status.success(), "{}", stderr(&out));

    // A file beside such a git directory is no main checkout's profile.
    std::fs::create_dir_all(root.join("proj/.claude")).unwrap();
    std::fs::write(root.join("proj/.claude/project.env"), "LINT_CMD=other\n").unwrap();
    let out = Command::new(root.join("proj/.git/hooks/pre-commit"))
        .current_dir(&wt)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(wt.join("ran").exists());
}

#[test]
fn the_git_hooks_check_the_pin_from_a_subdirectory() {
    let world = World::new("setup-env-subdir", Some(MARKING));
    with_env(&world, "LINT_CMD=\"true\"\n");
    assert!(world.setup().status.success());
    std::fs::create_dir_all(world.project().join("sub")).unwrap();
    for hook in ["pre-commit", "pre-push"] {
        let out = Command::new(world.project().join(".git/hooks").join(hook))
            .current_dir(world.project().join("sub"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{hook}: {}", stderr(&out));
    }
}
