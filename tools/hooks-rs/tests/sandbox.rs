//! `verify` runs the branch's code in a sandbox, or says why it cannot.
mod common;

use common::{executable, git, hook, run, sandbox_refuses, write, Output, Refused, TempDir};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;

/// A tool that runs the command it is given with no sandbox around it.
const NO_SANDBOX: &str =
    "#!/bin/sh\nwhile [ \"$1\" != bash ] && [ \"$1\" != sh ]; do shift; done\nexec \"$@\"\n";

struct Fixture(TempDir);

impl Fixture {
    /// A repository `r` whose profile is `env`, beside a home folder that holds a key.
    fn new(test: &str, env: &str) -> Fixture {
        let fixture = Fixture(TempDir::new(test));
        git(fixture.0.path(), &["init", "-q", "-b", "feature/x", "r"]);
        write(&fixture.path("home/.ssh/id_test"), "key\n");
        write(&fixture.path("r/.claude/project.env"), env);
        write(&fixture.path("r/.gitignore"), "out.log\n");
        fixture.commit();
        fixture
    }

    /// The canonical path, as the sandbox's rules name it.
    fn path(&self, name: &str) -> PathBuf {
        let root = self.0.path().canonicalize().expect("the scratch directory");
        root.join(name)
    }

    fn commit(&self) {
        git(&self.path("r"), &["add", "-A"]);
        git(&self.path("r"), &["commit", "-qm", "next"]);
    }

    fn verify(&self, env: &[(&str, &str)]) -> Output {
        let mut command = hook("verify");
        command
            .current_dir(self.path("r"))
            .env("HOME", self.path("home"))
            .envs(env.iter().copied());
        run(&mut command, "")
    }

    fn not_a_sandbox(&self) -> String {
        let tool = self.path("tool/none");
        executable(&tool, NO_SANDBOX);
        tool.display().to_string()
    }
}

/// Whether this run is itself inside a sandbox that takes no second one.
fn nested() -> bool {
    let inside = std::env::var_os("VERIFY_SANDBOXED").is_some();
    if inside && std::env::var_os("CI").is_none() {
        eprintln!("SKIPPED containment: this run is already inside verify's sandbox");
        return true;
    }
    sandbox_refuses(Refused::Sandbox)
}

#[test]
fn branch_code_reaches_nothing_outside_its_checkout() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("contained", "TEST_CMD=\"bash probe.sh\"\n");
    let secret = fixture.path("home/.ssh/id_test").display().to_string();
    let outside = fixture.path("outside").display().to_string();
    let checkout = fixture.path("r").display().to_string();
    // Each line succeeds only where the sandbox failed, and the first that does names itself.
    let probe = format!(
        r#"escaped() {{ echo "ESCAPED: $1" >&2; exit 1; }}
cat '{secret}' && escaped read
ln '{secret}' linked && cat linked && escaped link
ln -s '{secret}' pointed && cat pointed && escaped symlink
: >'{outside}' && [ "$(uname)" = Darwin ] && escaped write
mv '{checkout}' '{checkout}.moved' && escaped move
mv .git .git.moved && escaped git-moved
echo x >.git/config && escaped git-written
printenv GH_TOKEN && escaped token
rm -rf "$CARGO_HOME" "$CARGO_TARGET_DIR"
[ -d "$CARGO_HOME" ] && [ -d "$CARGO_TARGET_DIR" ] || escaped folder-removed
[ "$HOME" = '{home}' ] && escaped home
rm -f linked pointed
echo ran >out.log
"#,
        home = fixture.path("home").display(),
    );
    write(&fixture.path("r/probe.sh"), &probe);
    fixture.commit();

    let target = fixture.path("target").display().to_string();
    let out = fixture.verify(&[("GH_TOKEN", "t"), ("CARGO_TARGET_DIR", &target)]);
    assert_eq!(out.code, 0, "{}", out.text());
    let by = if cfg!(target_os = "macos") {
        "Sandbox: seatbelt.\n"
    } else {
        "Sandbox: bwrap.\n"
    };
    assert!(out.stdout.ends_with(by), "{}", out.stdout);
    assert_eq!(
        fs::read_to_string(fixture.path("r/out.log")).expect("the probe ran"),
        "ran\n"
    );
    assert!(!fixture.path("outside").exists());
    assert!(!fixture.path("r.moved").exists());
}

#[test]
fn install_and_lint_run_contained_too() {
    if nested() {
        return;
    }
    for (name, key) in [("install", "INSTALL_CMD"), ("lint", "LINT_CMD")] {
        let fixture = Fixture::new(name, "");
        let secret = fixture.path("home/.ssh/id_test").display().to_string();
        let mut env =
            format!("SOURCE_EXTENSIONS=\"ts\"\n{key}=\"! cat '{secret}' >/dev/null && : >out.log");
        // Only the install needs the keys that make verify run it.
        env += match key {
            "INSTALL_CMD" => " && mkdir -p deps\"\nDEPS_LOCKFILES=\"lock\"\nDEPS_DIRS=\"deps\"\n",
            _ => "\"\n",
        };
        write(&fixture.path("r/.claude/project.env"), &env);
        write(&fixture.path("r/.gitignore"), "out.log\ndeps/\n");
        write(&fixture.path("r/lock"), "1\n");
        write(&fixture.path("r/a.ts"), "let a\n");
        fixture.commit();

        let out = fixture.verify(&[]);
        assert_eq!(out.code, 0, "{key}: {}", out.text());
        assert!(fixture.path("r/out.log").exists(), "{key} did not run");
    }
}

#[test]
fn stops_where_the_tool_contains_nothing() {
    let fixture = Fixture::new("open-tool", "TEST_CMD=\": >out.log\"\n");
    let tool = fixture.not_a_sandbox();
    let out = fixture.verify(&[("VERIFY_SANDBOX_TOOL", &tool)]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr
            .contains("cannot run the branch's code in a sandbox")
            && out.stderr.contains("it read a file outside")
            || out.stderr.contains("it wrote a file outside"),
        "{}",
        out.stderr
    );
    assert!(!fixture.path("r/out.log").exists(), "branch code ran");
}

#[test]
fn stops_where_the_tool_does_not_start() {
    let fixture = Fixture::new("no-tool", "TEST_CMD=\": >out.log\"\n");
    let tool = fixture.path("tool/absent").display().to_string();
    let out = fixture.verify(&[("VERIFY_SANDBOX_TOOL", &tool)]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr.contains("VERIFY_SANDBOX=\"off\""),
        "{}",
        out.stderr
    );
    assert!(!fixture.path("r/out.log").exists(), "branch code ran");
}

/// The branch of an earlier run may have left a link where a folder of this run goes.
#[test]
fn refuses_a_link_in_place_of_a_folder_it_writes() {
    for (name, planted) in [("link-cargo", "cargo-home"), ("link-target", "target")] {
        let fixture = Fixture::new(name, "TEST_CMD=\"true\"\n");
        write(&fixture.path("kept/config.toml"), "mine\n");
        write(&fixture.path("kept/bin/tool"), "mine\n");
        symlink(fixture.path("kept"), fixture.path(planted)).expect("plant the link");
        let tool = fixture.not_a_sandbox();
        let target = fixture.path("target").display().to_string();
        let env = [
            ("VERIFY_SANDBOX_TOOL", tool.as_str()),
            ("CARGO_TARGET_DIR", target.as_str()),
        ];

        let out = fixture.verify(&env);
        assert_eq!(out.code, 1, "{planted}: {}", out.text());
        assert!(
            out.stderr.contains("is a link or a file"),
            "{planted}: {}",
            out.stderr
        );
        // The cargo folder is cleared before the target one is looked at.
        assert!(fixture.path("kept/config.toml").exists(), "{planted}");
        assert!(fixture.path("kept/bin/tool").exists(), "{planted}");
    }
}

#[test]
fn a_project_can_opt_out() {
    let fixture = Fixture::new("off", "VERIFY_SANDBOX=\"off\"\nTEST_CMD=\"true\"\n");
    let out = fixture.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.ends_with("Sandbox: off.\n"), "{}", out.stdout);
}

#[test]
fn refuses_a_value_it_does_not_know() {
    let fixture = Fixture::new("value", "VERIFY_SANDBOX=\"no\"\nTEST_CMD=\"true\"\n");
    let out = fixture.verify(&[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("leave it empty"), "{}", out.stderr);
}

#[test]
fn a_workers_own_run_keeps_to_the_workers_sandbox() {
    let fixture = Fixture::new("worker", "TEST_CMD=\"true\"\n");
    let tool = fixture.not_a_sandbox();
    let env = [
        ("VERIFY_SANDBOX_TOOL", tool.as_str()),
        ("AGENT_WORKER", "w-1"),
    ];
    // A home folder that can be written is not a worker's sandbox.
    let open = fixture.verify(&env);
    assert_eq!(open.code, 1, "{}", open.text());

    // As a worker's sandbox leaves it: no key to read, and no write to the home folder.
    fs::remove_dir_all(fixture.path("home/.ssh")).expect("remove the key");
    let read_only = fs::Permissions::from_mode(0o555);
    fs::set_permissions(fixture.path("home"), read_only).expect("chmod home");
    let out = fixture.verify(&env);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(
        out.stdout
            .ends_with("Sandbox: worker sandbox, not verify's.\n"),
        "{}",
        out.stdout
    );
}
