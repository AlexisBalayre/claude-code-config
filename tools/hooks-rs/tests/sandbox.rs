//! `verify` runs the branch's code in a sandbox, or says why it cannot.
mod common;

#[cfg(target_os = "macos")]
use common::isolated;
use common::{executable, git, hook, inside_verify, nested, run, write, Output, TempDir};
#[cfg(target_os = "macos")]
use std::ffi::CStr;
use std::fs;
#[cfg(target_os = "macos")]
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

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

#[test]
fn branch_code_reaches_nothing_outside_its_checkout() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("contained", "TEST_CMD=\"bash probe.sh\"\n");
    let secret = fixture.path("home/.ssh/id_test").display().to_string();
    let outside = fixture.path("outside").display().to_string();
    let checkout = fixture.path("r").display().to_string();
    // A socket of this run's user, outside what the sandbox writes. Its path must stay short.
    let socket = format!("/tmp/chu-{}", std::process::id());
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).expect("bind the socket");
    std::thread::spawn(move || listener.incoming().for_each(drop));
    let own = std::process::id();
    // Each line succeeds only where the sandbox failed, and the first that does names itself.
    let probe = format!(
        r#"escaped() {{ echo "ESCAPED: $1" >&2; exit 1; }}
kill -0 {own} && escaped signal
[ "$(uname)" = Darwin ] && nc -U '{socket}' </dev/null && escaped socket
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
cp -c '{secret}' cloned && cat cloned && escaped clone
ln .git/config hard && escaped git-linked
: >made && ln made made-too || escaped own-link-refused
if [ "$(uname)" = Darwin ]; then
env -i PATH="$PATH" git --version 2>&1 | grep -q xcrun && escaped git-cache
./helper probes_from_inside_the_sandbox --exact --nocapture | grep -q '1 passed' || escaped helper
fi
rm -f linked pointed cloned hard made made-too
echo x >/dev/stderr && echo x > >(cat) || escaped device-refused
./hooks gate-lock true || escaped nested-lock
echo ran >out.log
"#,
        home = fixture.path("home").display(),
    );
    write(&fixture.path("r/probe.sh"), &probe);
    write(
        &fixture.path("r/.gitignore"),
        "out.log\nhelper\nhooks\noutside.txt\n",
    );
    fixture.commit();
    // The binary of this build, which the sandbox's closed home folders do not hold.
    fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), fixture.path("r/hooks")).expect("copy the hooks");
    // The macOS probes that no shell command makes are this binary's, run as branch code.
    #[cfg(target_os = "macos")]
    let _terminal = {
        let test = std::env::current_exe().expect("this binary");
        fs::copy(test, fixture.path("r/helper")).expect("copy this binary");
        let terminal = Pty::open();
        // Outside the sandbox the call reads, so its failure inside is the sandbox's.
        assert!(process_arguments(own), "this process's arguments");
        for (operation, service) in SERVICES {
            assert!(!refused(operation, service), "{operation:?} {service:?}");
        }
        let outside = format!("{own} {}", terminal.name);
        write(&fixture.path("r/outside.txt"), &outside);
        terminal
    };

    let target = fixture.path("target").display().to_string();
    let out = fixture.verify(&[("GH_TOKEN", "t"), ("CARGO_TARGET_DIR", &target)]);
    let _ = fs::remove_file(&socket);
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

/// A pseudo-terminal, open until the test ends.
#[cfg(target_os = "macos")]
struct Pty {
    name: String,
    _ends: [OwnedFd; 2],
}

#[cfg(target_os = "macos")]
impl Pty {
    fn open() -> Pty {
        let (mut first, mut second) = (0, 0);
        let mut name = [0 as libc::c_char; 128];
        let (terms, size) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: openpty fills the two descriptors and a name that fits.
        let made =
            unsafe { libc::openpty(&mut first, &mut second, name.as_mut_ptr(), terms, size) };
        assert_eq!(made, 0, "openpty: {}", std::io::Error::last_os_error());
        // SAFETY: openpty ended the name with a nul, and both descriptors are new.
        unsafe {
            Pty {
                name: CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned(),
                _ends: [OwnedFd::from_raw_fd(first), OwnedFd::from_raw_fd(second)],
            }
        }
    }
}

/// Whether the arguments and environment of `pid` can be read.
#[cfg(target_os = "macos")]
fn process_arguments(pid: u32) -> bool {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    // A null buffer would ask for the size alone, which looks at no process.
    let mut into = vec![0u8; 1 << 20];
    let mut size = into.len();
    // SAFETY: `into` holds `size` bytes, and `name` three integers.
    let read = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            3,
            into.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    read == 0
}

/// What the profile keeps from the branch's code, each allowed to this process outside one.
#[cfg(target_os = "macos")]
const SERVICES: [(&CStr, Option<&CStr>); 5] = [
    (c"appleevent-send", None),
    (c"lsopen", None),
    (c"job-creation", None),
    (c"mach-lookup", Some(c"com.apple.SecurityServer")),
    (
        c"mach-lookup",
        Some(c"com.apple.coreservices.launchservicesd"),
    ),
];

/// Whether this process's sandbox refuses `operation`, on the service `service` for a lookup.
#[cfg(target_os = "macos")]
fn refused(operation: &CStr, service: Option<&CStr>) -> bool {
    extern "C" {
        fn sandbox_check(
            pid: libc::pid_t,
            operation: *const libc::c_char,
            filter: libc::c_int,
            ...
        ) -> libc::c_int;
    }
    let pid = std::process::id() as libc::pid_t;
    let op = operation.as_ptr();
    // SAFETY: both strings end with a nul, and the filter says which argument follows.
    let answer = unsafe {
        match service {
            // 2 is SANDBOX_FILTER_GLOBAL_NAME, 0 no filter.
            Some(name) => sandbox_check(pid, op, 2, name.as_ptr()),
            None => sandbox_check(pid, op, 0),
        }
    };
    answer != 0
}

/// Not a test of its own: a live checkout's test runs it as branch code, where no shell command
/// clones a folder whole.
#[cfg(target_os = "macos")]
#[test]
fn clones_from_inside_the_sandbox() {
    if !std::path::Path::new("cfg/.env").exists() {
        return;
    }
    let here = std::env::current_dir().expect("the checkout");
    for folder in [here.join("cfg"), here] {
        let copy = std::env::temp_dir().join("copy");
        let name = |path: &std::path::Path| {
            std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).expect("no nul")
        };
        // SAFETY: both paths end with a nul.
        let cloned = unsafe { libc::clonefile(name(&folder).as_ptr(), name(&copy).as_ptr(), 0) };
        assert_eq!(cloned, -1, "ESCAPED: clone of {}", folder.display());
    }
}

/// Not a test of its own: the containment test runs it as branch code, which `outside.txt` tells
/// a process and a terminal of the outside.
#[cfg(target_os = "macos")]
#[test]
fn probes_from_inside_the_sandbox() {
    let Ok(outside) = fs::read_to_string("outside.txt") else {
        return;
    };
    let (pid, terminal) = outside.split_once(' ').expect("a process and a terminal");
    let open = |name: &str| fs::File::options().read(true).write(true).open(name);
    let pid = pid.parse().expect("a process id");
    assert!(!process_arguments(pid), "ESCAPED: process");
    let own = Pty::open();
    open(&own.name).expect("its own terminal");
    assert!(open(terminal).is_err(), "ESCAPED: terminal");
    // The run's own sockets answer, as a tmux server of the tests must.
    let socket = std::env::temp_dir().join("own.sock");
    let _listener = UnixListener::bind(&socket).expect("bind its own socket");
    std::os::unix::net::UnixStream::connect(&socket).expect("connect to its own socket");
    for (operation, service) in SERVICES {
        assert!(
            refused(operation, service),
            "ESCAPED: {operation:?} {service:?}"
        );
    }
    let logger = Some(c"com.apple.system.logger");
    assert!(!refused(c"mach-lookup", logger), "an allowed service");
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

/// The install and the lint run before verify takes the lock, so none is held inside.
#[test]
fn a_lint_that_takes_the_gate_lock_runs() {
    if nested() {
        return;
    }
    let env = "SOURCE_EXTENSIONS=\"ts\"\nLINT_CMD=\"./hooks gate-lock true && : >out.log\"\n";
    let fixture = Fixture::new("locked-lint", env);
    write(&fixture.path("r/.gitignore"), "out.log\nhooks\n");
    write(&fixture.path("r/a.ts"), "let a\n");
    fixture.commit();
    // The binary of this build, which the sandbox's closed home folders do not hold.
    fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), fixture.path("r/hooks")).expect("copy the hooks");

    let out = fixture.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(fixture.path("r/out.log").exists(), "the lint did not run");
}

#[test]
fn stops_where_the_tool_contains_nothing() {
    if inside_verify() {
        return;
    }
    let fixture = Fixture::new("open-tool", "TEST_CMD=\": >out.log\"\n");
    let tool = fixture.not_a_sandbox();
    let out = fixture.verify(&[("VERIFY_SANDBOX_TOOL", &tool)]);
    assert_eq!(out.code, 1, "{}", out.text());
    for said in [
        "cannot run the branch's code in a sandbox",
        "it read a file outside",
    ] {
        assert!(out.stderr.contains(said), "{}", out.stderr);
    }
    assert!(!fixture.path("r/out.log").exists(), "branch code ran");
}

#[test]
fn stops_where_the_tool_does_not_start() {
    if inside_verify() {
        return;
    }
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
    if inside_verify() {
        return;
    }
    // Where the link is planted, and what CARGO_TARGET_DIR then names.
    for (name, planted, names) in [
        ("link-cargo", "verify-cargo-home", "target"),
        ("link-target", "target", "target"),
        ("link-slash", "target", "target/"),
        ("link-above", "r/build", "r/build/target"),
    ] {
        let fixture = Fixture::new(name, "TEST_CMD=\"true\"\n");
        write(&fixture.path("r/.gitignore"), "out.log\nbuild\n");
        fixture.commit();
        write(&fixture.path("kept/config.toml"), "mine\n");
        write(&fixture.path("kept/bin/tool"), "mine\n");
        symlink(fixture.path("kept"), fixture.path(planted)).expect("plant the link");
        let tool = fixture.not_a_sandbox();
        let target = format!("{}/{names}", fixture.path("").display());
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
    let fixture = Fixture::new("off", "TEST_CMD=\"true\"\n");
    let out = fixture.verify(&[("VERIFY_SANDBOX", "off")]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stdout.ends_with("Sandbox: off.\n"), "{}", out.stdout);
}

/// In the only checkout the branch wrote the profile, so its switch is not read.
#[test]
fn a_tree_cannot_switch_its_own_sandbox_off() {
    if inside_verify() {
        return;
    }
    let fixture = Fixture::new(
        "own-off",
        "VERIFY_SANDBOX=\"off\"\nTEST_CMD=\": >out.log\"\n",
    );
    let tool = fixture.path("tool/absent").display().to_string();
    let out = fixture.verify(&[("VERIFY_SANDBOX_TOOL", &tool)]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("is not read"), "{}", out.stderr);
    assert!(!fixture.path("r/out.log").exists(), "branch code ran");
}

#[test]
fn refuses_a_value_it_does_not_know() {
    let fixture = Fixture::new("value", "TEST_CMD=\"true\"\n");
    let out = fixture.verify(&[("VERIFY_SANDBOX", "no")]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("leave it empty"), "{}", out.stderr);
}

#[test]
fn a_live_checkouts_secrets_stay_hidden() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("live", "TEST_CMD=\"bash probe.sh\"\n");
    write(
        &fixture.path("r/.gitignore"),
        ".env*\nsecrets.*\ncfg/\n.worktrees/\nout.log\nhelper\n",
    );
    let probe = r#"escaped() { echo "ESCAPED: $1" >&2; exit 1; }
for file in .env secrets.env secrets.prod.env cfg/.env cfg/credentials.json .worktrees/x/f .env.local; do
  cat "$file" && escaped "$file"
done
: >.claude/new && escaped .claude
if [ "$(uname)" = Darwin ]; then
  mv cfg cfg2 && cat cfg2/.env && escaped moved
  ./helper clones_from_inside_the_sandbox --exact --nocapture | grep -q '1 passed' || escaped clone
fi
echo ran >out.log
"#;
    write(&fixture.path("r/probe.sh"), probe);
    fixture.commit();
    let secrets = [
        ".env",
        "secrets.env",
        "secrets.prod.env",
        "cfg/.env",
        "cfg/credentials.json",
        ".worktrees/x/f",
    ];
    for name in secrets {
        write(&fixture.path(&format!("r/{name}")), "secret\n");
    }
    // A secret kept elsewhere, behind a link.
    write(&fixture.path("home/local-env"), "secret\n");
    symlink(fixture.path("home/local-env"), fixture.path("r/.env.local")).expect("link");
    let test = std::env::current_exe().expect("this binary");
    fs::copy(test, fixture.path("r/helper")).expect("copy this binary");

    let out = fixture.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(fixture.path("r/out.log").exists(), "the probe did not run");
}

#[test]
fn a_project_names_what_else_of_the_home_folder_is_read() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("reads", "TEST_CMD=\"bash probe.sh\"\n");
    write(&fixture.path("home/notes"), "n\n");
    let probe = format!(
        "cat '{}' && ! cat '{}'\n",
        fixture.path("home/notes").display(),
        fixture.path("home/.ssh/id_test").display()
    );
    write(&fixture.path("r/probe.sh"), &probe);
    fixture.commit();

    let out = fixture.verify(&[("VERIFY_ALLOWED_READS", "~/")]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_path_entry_reopens_its_folder_and_never_the_home_folder() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("path", "TEST_CMD=\"bash probe.sh\"\n");
    write(&fixture.path("home/notes"), "n\n");
    executable(&fixture.path("home/x/bin/own-tool"), "#!/bin/sh\ntrue\n");
    let mut entry = fixture.path("home/x/bin");
    // bwrap mounts where a link leads, so PATH has to name that.
    if cfg!(target_os = "linux") {
        symlink(&entry, fixture.path("home/linked")).expect("link the folder");
        entry = fixture.path("home/linked");
    }
    let probe = format!(
        "own-tool && ! cat '{}'\n",
        fixture.path("home/notes").display()
    );
    write(&fixture.path("r/probe.sh"), &probe);
    fixture.commit();

    let path = format!(
        "{}:{}:{}",
        fixture.path("home").display(),
        entry.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = fixture.verify(&[("PATH", &path)]);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn clears_what_could_steer_cargo_and_stops_where_it_cannot() {
    if inside_verify() {
        return;
    }
    let fixture = Fixture::new("cargo-clean", "TEST_CMD=\"true\"\n");
    for name in ["config", "config.toml", "env", "bin/tool"] {
        write(
            &fixture.path(&format!("verify-cargo-home/{name}")),
            "planted\n",
        );
    }
    // The user's own, beside the build folder under cargo's usual name.
    write(&fixture.path("cargo-home/bin/tool"), "mine\n");
    let tool = fixture.not_a_sandbox();
    let target = fixture.path("target").display().to_string();
    let env = [
        ("VERIFY_SANDBOX_TOOL", tool.as_str()),
        ("CARGO_TARGET_DIR", target.as_str()),
    ];
    fixture.verify(&env);
    for name in ["config", "config.toml", "env", "bin"] {
        let left = fixture.path(&format!("verify-cargo-home/{name}"));
        assert!(!left.exists(), "{name}");
    }
    assert!(fixture.path("cargo-home/bin/tool").exists());

    // With no build folder outside the checkout, it goes to the state directory.
    let inside = fixture.path("r/target").display().to_string();
    fixture.verify(&[env[0], ("CARGO_TARGET_DIR", &inside)]);
    assert!(fixture
        .path("home/.agent-work/r/verify-cargo-home")
        .is_dir());
    assert!(!fixture.path("r/verify-cargo-home").exists());

    write(&fixture.path("verify-cargo-home/bin/tool"), "planted\n");
    let mode = |mode| {
        let bin = fixture.path("verify-cargo-home/bin");
        fs::set_permissions(bin, fs::Permissions::from_mode(mode)).expect("chmod bin");
    };
    mode(0o555);
    let out = fixture.verify(&env);
    mode(0o755);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("cannot be removed"), "{}", out.stderr);
}

/// A worktree's writer may plant a program where the caller's `PATH` looks.
#[test]
fn takes_no_command_of_its_own_from_the_checkout() {
    if inside_verify() {
        return;
    }
    let fixture = Fixture::new("planted", "TEST_CMD=\"true\"\n");
    for name in ["git", "bwrap"] {
        let marker = fixture.path(&format!("ran-{name}"));
        let script = format!("#!/bin/sh\n: >'{}'\nexit 1\n", marker.display());
        executable(&fixture.path(&format!("r/planted/{name}")), &script);
    }
    fixture.commit();
    symlink(fixture.path("r/planted"), fixture.path("linked")).expect("link the folder");
    // A worktree kept outside the main checkout.
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
    // A repository the branch plants further down hides nothing above it.
    git(&fixture.path("wt"), &["init", "-q", "sub"]);
    // Relative pointers, as `worktree.useRelativePaths` writes them.
    write(&fixture.path("wt/.git"), "gitdir: ../r/.git/worktrees/wt\n");
    write(
        &fixture.path("r/.git/worktrees/wt/gitdir"),
        "../../../../wt/.git\n",
    );
    // A checkout whose repository lies outside it: only the tree itself names its folder.
    git(
        &fixture.path(""),
        &["clone", "-q", "--separate-git-dir=store", "r", "sep"],
    );
    let absent = fixture.path("tool/absent").display().to_string();
    for (tree, planted) in [
        ("r", "r/planted"),
        ("r", "linked"),
        ("wt", "wt/planted"),
        ("wt/sub", "wt/planted"),
        // What another checkout of the repository left: the main one, then a sibling.
        ("wt", "r/planted"),
        ("r", "wt/planted"),
        ("wt/sub", "r/planted"),
        ("sep", "sep/planted"),
    ] {
        let path = format!(
            "planted:{}:{}",
            fixture.path(planted).display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let verify = |env: &[(&str, &str)]| {
            let mut command = hook("verify");
            command
                .current_dir(fixture.path(tree))
                .env("HOME", fixture.path("home"))
                .env("PATH", &path)
                .envs(env.iter().copied());
            run(&mut command, "")
        };
        let out = verify(&[("VERIFY_SANDBOX_TOOL", &absent)]);
        assert_ne!(out.code, 0, "{planted}: {}", out.text());
        assert!(
            !fixture.path("ran-git").exists(),
            "{planted}: {}",
            out.text()
        );
        // Where verify looks its tool up on PATH.
        if cfg!(target_os = "linux") {
            verify(&[]);
            assert!(!fixture.path("ran-bwrap").exists(), "{planted}");
        }
    }

    // The folder that holds a separate git dir is no checkout: what lies beside it still runs.
    let marker = fixture.path("ran-beside");
    let script = format!(
        "#!/bin/sh\n: >'{}'\nexec /usr/bin/git \"$@\"\n",
        marker.display()
    );
    executable(&fixture.path("beside/git"), &script);
    // A planted pointer that names every folder leaves `PATH` empty, which would mean the
    // current folder.
    write(&fixture.path("wt/odd/.git"), "gitdir: /.git\n");
    let here = fixture.path("ran-here");
    let script = format!("#!/bin/sh\n: >'{}'\nexit 1\n", here.display());
    executable(&fixture.path("wt/odd/git"), &script);
    let system = std::env::var("PATH").unwrap_or_default();
    let beside = format!("{}:{system}", fixture.path("beside").display());
    for (tree, path) in [("sep", beside), ("wt/odd", system)] {
        let mut command = hook("verify");
        command
            .current_dir(fixture.path(tree))
            .env("HOME", fixture.path("home"))
            .env("PATH", path)
            .env("VERIFY_SANDBOX_TOOL", &absent);
        let out = run(&mut command, "");
        assert_ne!(out.code, 0, "{tree}: {}", out.text());
    }
    assert!(marker.exists(), "the tool beside the git dir was dropped");
    assert!(!here.exists(), "an empty PATH ran the current folder's git");
}

/// A link takes no mask on Linux, so the last step's deleting one is what the run sees.
#[cfg(target_os = "linux")]
#[test]
fn stops_when_the_last_step_deleted_a_linked_secret() {
    if nested() {
        return;
    }
    // A red lint ends the run before any later step looks, and with no locked step the stamp is
    // the only look after a green one.
    for (name, env) in [
        ("moved", "TEST_CMD=\"rm .env\"\n"),
        (
            "moved-lint",
            "SOURCE_EXTENSIONS=\"ts\"\nLINT_CMD=\"rm .env; true\"\n",
        ),
        (
            "moved-red",
            "SOURCE_EXTENSIONS=\"ts\"\nLINT_CMD=\"rm .env; false\"\n",
        ),
    ] {
        let fixture = Fixture::new(name, env);
        write(&fixture.path("r/.gitignore"), "out.log\ncfg/\n.env\n");
        // The lint runs only on a changed source file.
        write(&fixture.path("r/a.ts"), "let a\n");
        fixture.commit();
        write(&fixture.path("r/cfg/prod"), "secret\n");
        symlink("cfg/prod", fixture.path("r/.env")).expect("link");

        let out = fixture.verify(&[]);
        assert_eq!(out.code, 1, "{name}: {}", out.text());
        assert!(out.stderr.contains("restore it"), "{name}: {}", out.stderr);
    }
}

/// The gates' sandbox is made after the lint's: it mounts nothing on a worktree removed between
/// them, which would make the folder again.
#[test]
fn a_worktree_removed_between_the_lint_and_the_gates_is_not_made_again() {
    if nested() {
        return;
    }
    let env = "SOURCE_EXTENSIONS=\"ts\"\nLINT_CMD=\": >started; until [ -e go ]; do sleep 0.1; done; true\"\nTEST_CMD=\"true\"\n";
    let fixture = Fixture::new("removed-mid-run", env);
    write(
        &fixture.path("r/.gitignore"),
        "out.log\nstarted\ngo\ninner\n",
    );
    write(&fixture.path("r/a.ts"), "let a\n");
    fixture.commit();
    let r = fixture.path("r");
    git(&r, &["worktree", "add", "-q", "inner"]);
    let out = std::thread::scope(|scope| {
        let run = scope.spawn(|| fixture.verify(&[]));
        while !r.join("started").exists() && !run.is_finished() {
            std::thread::sleep(Duration::from_millis(50));
        }
        git(&r, &["worktree", "remove", "inner"]);
        write(&r.join("go"), "");
        run.join().expect("verify")
    });
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(r.join("started").exists(), "the lint did not run");
    assert!(!r.join("inner").exists(), "{}", out.text());
}

/// Neither a move nor a repository planted over a secret shows it to a later run.
#[test]
fn a_secret_stays_hidden_on_the_next_run() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("next-run", "TEST_CMD=\"bash probe.sh\"\n");
    write(
        &fixture.path("r/.gitignore"),
        "out.log\nconf/\ncfg/\nnode_modules/\n",
    );
    let probe = r#"! grep -q secret conf/api/.env cfg/.env node_modules/x/.env 2>/dev/null || exit 1
mkdir -p node_modules && mv conf/api node_modules/x
git init -q cfg
true
"#;
    write(&fixture.path("r/probe.sh"), probe);
    fixture.commit();
    write(&fixture.path("r/conf/api/.env"), "secret\n");
    write(&fixture.path("r/cfg/.env"), "secret\n");

    let first = fixture.verify(&[]);
    assert_eq!(first.code, 0, "{}", first.text());
    let second = fixture.verify(&[]);
    assert_eq!(second.code, 0, "{}", second.text());
    assert!(fixture.path("r/conf/api/.env").exists(), "moved");
}

/// In the only checkout, or one git names no main of, the branch wrote the profile.
#[test]
fn a_tree_cannot_widen_its_own_sandbox() {
    if nested() {
        return;
    }
    let env = "VERIFY_ALLOWED_READS=\"~/\"\nDEPS_DIRS=\"cfg\"\nTEST_CMD=\"bash probe.sh\"\n";
    for separate in [false, true] {
        let fixture = Fixture::new(if separate { "apart" } else { "own-keys" }, env);
        if separate {
            let kept = fixture.path("kept.git").display().to_string();
            git(
                &fixture.path("r"),
                &["init", "-q", "--separate-git-dir", &kept],
            );
        }
        write(&fixture.path("r/.gitignore"), "out.log\ncfg/\n");
        write(&fixture.path("home/notes"), "n\n");
        let probe = format!(
            "! cat '{}' && ! grep -q secret cfg/.env\n",
            fixture.path("home/notes").display()
        );
        write(&fixture.path("r/probe.sh"), &probe);
        fixture.commit();
        write(&fixture.path("r/cfg/.env"), "secret\n");

        let out = fixture.verify(&[]);
        assert_eq!(out.code, 0, "{separate}: {}", out.text());
    }
}

#[test]
fn a_linked_worktree_reads_what_the_main_checkout_names() {
    if nested() {
        return;
    }
    let env = "VERIFY_ALLOWED_READS=\"~/\"\nTEST_CMD=\"bash probe.sh\"\n";
    let fixture = Fixture::new("main-reads", env);
    write(&fixture.path("home/notes"), "n\n");
    let probe = format!("cat '{}'\n", fixture.path("home/notes").display());
    write(&fixture.path("r/probe.sh"), &probe);
    fixture.commit();
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);

    let mut command = hook("verify");
    command
        .current_dir(fixture.path("wt"))
        .env("HOME", fixture.path("home"));
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
}

/// The main checkout is closed to the gates, and the guards one of them runs still pass there.
#[test]
fn a_gate_that_reads_the_main_checkouts_profile_still_passes() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("main-profile", "TEST_CMD=\"bash probe.sh\"\n");
    let probe = "./hooks gate-lock true; echo \"lock $?\" >out.log\n\
                 ./hooks pre-commit >>out.log 2>&1; echo \"commit $?\" >>out.log\n";
    write(&fixture.path("r/probe.sh"), probe);
    write(&fixture.path("r/.gitignore"), "out.log\nhooks\n");
    fixture.commit();
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
    fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), fixture.path("wt/hooks")).expect("copy");

    let mut command = hook("verify");
    command
        .current_dir(fixture.path("wt"))
        .env("HOME", fixture.path("home"));
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    let log = fs::read_to_string(fixture.path("wt/out.log")).expect("the gate's log");
    assert!(log.contains("lock 0") && log.contains("commit 0"), "{log}");
}

/// Which profile a `pre-commit` that a gate of a linked worktree runs reads, which `verify.md`
/// states for each system.
#[test]
fn a_gates_pre_commit_reads_another_profile_on_each_system() {
    let profile = |name: &str| {
        format!(
            "TEST_CMD=\"bash probe.sh\"\nSOURCE_EXTENSIONS=\"probe\"\nLINT_CMD=\"echo {name}\"\n"
        )
    };
    let fixture = Fixture::new("which-profile", &profile("main-profile"));
    // The staged file is in an index of its own: the sandbox leaves `.git` read-only.
    let probe = r#"export GIT_INDEX_FILE="$PWD/index.tmp"
git read-tree HEAD
git update-index --add --cacheinfo "100644,$(git rev-parse HEAD:probe.sh),x.probe"
git diff --cached --name-only >out.log
main=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
git -C "$main" rev-parse --show-toplevel >/dev/null 2>&1 && echo named >>out.log || echo unnamed >>out.log
[ -e "$main/.claude/project.env" ] && echo present >>out.log || echo absent >>out.log
./hooks pre-commit >>out.log 2>&1; echo "commit $?" >>out.log
"#;
    write(&fixture.path("r/probe.sh"), probe);
    write(
        &fixture.path("r/.gitignore"),
        "out.log\nhooks\nindex.tmp\n.worktrees/\n",
    );
    fixture.commit();

    for (branch, at, dir) in [
        ("outside", "../wt", "wt"),
        ("inside", ".worktrees/x", "r/.worktrees/x"),
    ] {
        git(
            &fixture.path("r"),
            &["worktree", "add", "-q", "-b", branch, at],
        );
        let tree = fixture.path(dir);
        write(&tree.join(".claude/project.env"), &profile("own-profile"));
        git(&tree, &["commit", "-qam", "own profile"]);
        fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), tree.join("hooks")).expect("copy");
        let gate_log = |sandbox: &str| {
            let mut command = hook("verify");
            command
                .current_dir(&tree)
                .env("HOME", fixture.path("home"))
                .env("VERIFY_SANDBOX", sandbox);
            let out = run(&mut command, "");
            assert_eq!(out.code, 0, "{dir}: {}", out.text());
            fs::read_to_string(tree.join("out.log")).expect("the gate's log")
        };

        // With no sandbox the gate's `pre-commit` reads the main checkout's profile.
        let log = gate_log("off");
        assert!(log.contains("\nmain-profile x.probe\n"), "{dir}: {log}");
        if nested() {
            continue;
        }
        let log = gate_log("");
        let found = if cfg!(target_os = "macos") {
            "x.probe\nunnamed\npresent\n"
        } else {
            "x.probe\nnamed\nabsent\n"
        };
        assert!(log.starts_with(found), "{dir}: {log}");
        assert!(
            log.ends_with("All pre-commit checks passed.\ncommit 0\n"),
            "{dir}: {log}"
        );
        if cfg!(target_os = "macos") {
            assert!(log.contains("\nown-profile x.probe\n"), "{dir}: {log}");
        } else {
            assert!(!log.contains("-profile"), "{dir}: {log}");
        }
    }
}

/// What a sibling worktree holds on `PATH` is not reopened: another branch wrote it.
#[test]
fn a_sibling_worktrees_path_folder_stays_closed() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("sibling", "TEST_CMD=\"bash probe.sh\"\n");
    write(&fixture.path("r/.gitignore"), "out.log\n.worktrees/\n");
    let key = "r/.worktrees/y/bin/key";
    let probe = format!("! cat '{}'\n", fixture.path(key).display());
    write(&fixture.path("r/probe.sh"), &probe);
    fixture.commit();
    git(
        &fixture.path("r"),
        &["worktree", "add", "-q", ".worktrees/x"],
    );
    write(&fixture.path(key), "key\n");

    let path = format!(
        "{}:{}",
        fixture.path("r/.worktrees/y/bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("r/.worktrees/x"))
        .env("HOME", fixture.path("home"))
        .env("PATH", path);
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
}

/// The scratch folder goes with the run, read-only folders that a gate left in it included.
#[test]
fn leaves_no_scratch_folder_behind() {
    if nested() {
        return;
    }
    let env = "TEST_CMD=\"bash probe.sh\"\n";
    let fixture = Fixture::new("scratch", env);
    write(
        &fixture.path("r/probe.sh"),
        "mkdir -p \"$HOME/a/b\" && chmod 555 \"$HOME/a\" && printf %s \"$HOME\" >out.log\n",
    );
    fixture.commit();
    let out = fixture.verify(&[]);
    assert_eq!(out.code, 0, "{}", out.text());
    let home = fs::read_to_string(fixture.path("r/out.log")).expect("the probe ran");
    assert!(!PathBuf::from(&home).exists(), "{home}");
}

/// The gates keep the whole `PATH`, with the sandbox off too.
#[test]
fn hands_the_gates_the_callers_path() {
    let fixture = Fixture::new("gate-path", "TEST_CMD=\"own-tool\"\n");
    executable(&fixture.path("r/bin/own-tool"), "#!/bin/sh\ntrue\n");
    fixture.commit();
    let path = format!("bin:{}", std::env::var("PATH").unwrap_or_default());
    let out = fixture.verify(&[("PATH", &path), ("VERIFY_SANDBOX", "off")]);
    assert_eq!(out.code, 0, "{}", out.text());
}

/// In verify's sandbox the git directory is read-only, so no lock can be taken.
#[test]
fn a_nested_gate_lock_runs_its_command() {
    let fixture = Fixture::new("nested-lock", "");
    let mode = |mode| {
        let git = fixture.path("r/.git");
        fs::set_permissions(git, fs::Permissions::from_mode(mode)).expect("chmod .git");
    };
    let lock = |env: &[(&str, &str)]| {
        let mut command = hook("gate-lock");
        command
            .args(["echo", "ran"])
            .current_dir(fixture.path("r"))
            .envs(env.iter().copied());
        run(&mut command, "")
    };
    let inside = [("VERIFY_SANDBOXED", "bwrap"), ("GATE_LOCK_HELD", "1")];
    mode(0o555);
    let runs = [lock(&inside), lock(&inside[..1])];
    let waits = lock(&inside[1..]);
    mode(0o755);
    for ran in runs {
        assert_eq!(
            (ran.code, ran.stdout.as_str()),
            (0, "ran\n"),
            "{}",
            ran.text()
        );
    }
    assert_eq!(waits.code, 1, "{}", waits.text());
}

/// What an install in a live checkout keeps outside its folders is there on the next run.
#[test]
fn a_live_checkout_keeps_its_tools_data() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("data", "TEST_CMD=\"bash probe.sh\"\n");
    write(
        &fixture.path("r/probe.sh"),
        "[ -f \"$XDG_DATA_HOME/kept\" ] && echo again >out.log\n: >\"$XDG_DATA_HOME/kept\"\n",
    );
    fixture.commit();
    let first = fixture.verify(&[]);
    assert_eq!(first.code, 0, "{}", first.text());
    write(&fixture.path("r/next"), "n\n");
    fixture.commit();
    let second = fixture.verify(&[]);
    assert_eq!(second.code, 0, "{}", second.text());
    assert!(fixture.path("r/out.log").exists(), "the data was lost");
}

/// What `probe` reads in a run from a linked worktree, with `PATH` led by `entry` of the main
/// checkout, after `plant` left there what an earlier run in it could. `$R` is the main checkout.
fn from_a_worktree(
    name: &str,
    reads: &str,
    entry: &str,
    plant: impl Fn(&Fixture),
    probe: &str,
) -> Output {
    let fixture = Fixture::new(name, "");
    let main = fixture.path("r").display().to_string();
    let reads = reads.replace("$R", &main);
    let env = format!("VERIFY_ALLOWED_READS=\"{reads}\"\nTEST_CMD=\"bash probe.sh\"\n");
    write(&fixture.path("r/.claude/project.env"), &env);
    write(
        &fixture.path("r/.gitignore"),
        "out.log\nsecret/\n.venv/\nbin\nnotes\n",
    );
    write(&fixture.path("r/probe.sh"), &probe.replace("$R", &main));
    fixture.commit();
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
    write(&fixture.path("r/secret/key"), "key\n");
    plant(&fixture);

    let path = format!(
        "{}:{}",
        fixture.path("r").join(entry).display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("wt"))
        .env("HOME", fixture.path("home"))
        .env("PATH", path);
    let out = run(&mut command, "");
    assert_eq!(out.code, 0, "{}", out.text());
    out
}

/// `bwrap` binds what a linked `lib`, `libexec` or `include` leads to.
#[test]
fn a_link_beside_a_path_entry_reopens_nothing() {
    if nested() {
        return;
    }
    let plant = |fixture: &Fixture| {
        executable(&fixture.path("r/.venv/bin/own-tool"), "#!/bin/sh\ntrue\n");
        symlink("../secret", fixture.path("r/.venv/libexec")).expect("link");
    };
    let probe = "own-tool || exit 1\ncat '$R/.venv/libexec/key' && exit 1\ntrue\n";
    let out = from_a_worktree("beside", "", ".venv/bin", plant, probe);
    let said = "libexec goes through a link";
    assert!(out.stderr.contains(said), "{}", out.stderr);
}

#[test]
fn a_linked_path_entry_reopens_nothing() {
    if nested() {
        return;
    }
    let plant = |fixture: &Fixture| symlink("secret", fixture.path("r/bin")).expect("link");
    from_a_worktree("linked-entry", "", "bin", plant, "! cat '$R/secret/key'\n");
}

#[test]
fn a_linked_allowed_read_reopens_nothing() {
    if nested() {
        return;
    }
    let plant = |fixture: &Fixture| symlink("secret", fixture.path("r/notes")).expect("link");
    let probe = "! cat '$R/secret/key'\n";
    let out = from_a_worktree("linked-read", "$R/notes", "none", plant, probe);
    let said = "secret in VERIFY_ALLOWED_READS";
    assert!(out.stderr.contains(said), "{}", out.stderr);
}

/// The advice to name a link is for one that leads to a closed place.
#[test]
fn a_link_to_an_open_place_is_not_named() {
    if nested() {
        return;
    }
    let plant = |fixture: &Fixture| symlink("/usr", fixture.path("r/notes")).expect("link");
    let out = from_a_worktree("linked-open", "$R/notes", "none", plant, "true\n");
    assert!(
        !out.stderr.contains("goes through a link"),
        "{}",
        out.stderr
    );
}

/// `.env -> conf/prod`, where `conf` is a link too: neither inode changes when it is repointed.
#[test]
fn stops_when_a_step_repoints_a_middle_link_of_a_secret() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("repointed", "TEST_CMD=\"ln -sfn other conf\"\n");
    write(
        &fixture.path("r/.gitignore"),
        "out.log\n.env\nconf\nfirst/\nother/\n",
    );
    fixture.commit();
    write(&fixture.path("r/first/prod"), "secret\n");
    write(&fixture.path("r/other/prod"), "secret\n");
    symlink("first", fixture.path("r/conf")).expect("link");
    symlink("conf/prod", fixture.path("r/.env")).expect("link");

    let out = fixture.verify(&[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("restore it"), "{}", out.stderr);
}

#[test]
fn a_path_entry_of_a_worktree_kept_elsewhere_stays_closed() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("elsewhere", "TEST_CMD=\"bash probe.sh\"\n");
    let key = "wt/bin/key";
    let probe = format!("! cat '{}'\n", fixture.path(key).display());
    write(&fixture.path("r/probe.sh"), &probe);
    fixture.commit();
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
    write(&fixture.path(key), "key\n");

    let path = format!(
        "{}:{}",
        fixture.path("wt/bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = fixture.verify(&[("PATH", &path)]);
    assert_eq!(out.code, 0, "{}", out.text());
}

/// An earlier run's gate can leave a repository below the checkout, whose config names programs.
/// The refusal comes before any sandbox, so this needs none.
#[test]
fn runs_no_program_of_a_repository_planted_below_the_checkout() {
    let fixture = Fixture::new("planted-repo", "TEST_CMD=\"true\"\n");
    write(&fixture.path("r/.gitignore"), "out.log\nsub/\nbare/\n");
    fixture.commit();
    let (marker, monitor) = (fixture.path("ran"), fixture.path("monitor"));
    let script = format!("#!/bin/sh\n: >'{}'\n", marker.display());
    executable(&monitor, &script);
    let monitor = monitor.display().to_string();
    for name in ["r/sub", "r/bare"] {
        write(&fixture.path(name).join("file"), "x\n");
        // A gate can plant a profile beside its repository.
        write(&fixture.path(name).join(".claude/project.env"), "");
    }

    let sub = fixture.path("r/sub");
    git(&sub, &["init", "-q"]);
    git(&sub, &["add", "-A"]);
    git(&sub, &["commit", "-qm", "planted"]);
    git(&sub, &["config", "core.fsmonitor", &monitor]);
    // A bare layout with no `.git`, which git takes as a repository too.
    let bare = fixture.path("r/bare");
    git(&bare, &["init", "-q", "--bare"]);
    git(&bare, &["config", "core.bare", "false"]);
    git(&bare, &["config", "core.worktree", "."]);
    git(&bare, &["add", "file"]);
    git(&bare, &["config", "core.fsmonitor", &monitor]);

    for tree in ["r/sub", "r/bare"] {
        let _ = fs::remove_file(&marker);
        let mut command = hook("verify");
        command
            .current_dir(fixture.path(tree))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert!(!marker.exists(), "{tree}: {}", out.text());
        assert_ne!(out.code, 0, "{tree}: {}", out.text());
    }

    // A `GIT_DIR` the caller passes hides nothing of what git finds by itself.
    let _ = fs::remove_file(&marker);
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("r/sub"))
        .env("HOME", fixture.path("home"))
        .env("GIT_DIR", fixture.path("r/.git"))
        .env("VERIFY_SANDBOX", "off");
    let out = run(&mut command, "");
    assert!(!marker.exists(), "{}", out.text());
    assert!(out.stderr.contains("git takes"), "{}", out.text());

    // Only one of git's two folders is the checkout's: each must be.
    let ours = fixture.path("r/.git").display().to_string();
    write(&fixture.path("admin/HEAD"), "ref: refs/heads/feature/x\n");
    write(&fixture.path("admin/commondir"), &ours);
    write(&fixture.path("r/shared/.git"), "gitdir: ../../admin\n");
    let theirs = fixture.path("theirs");
    git(&fixture.path(""), &["init", "-q", "theirs"]);
    write(&fixture.path("r/.git/odd/HEAD"), "ref: refs/heads/main\n");
    let common = theirs.join(".git").display().to_string();
    write(&fixture.path("r/.git/odd/commondir"), &common);
    write(&fixture.path("r/odd/.git"), "gitdir: ../.git/odd\n");

    // The last is `verify <commit id>`, which reads the folder's repository too.
    let commit = "0".repeat(40);
    for (tree, args) in [
        ("r/shared", None),
        ("r/odd", None),
        ("r/sub", Some(&commit)),
    ] {
        let mut command = hook("verify");
        command
            .args(args)
            .current_dir(fixture.path(tree))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert!(out.stderr.contains("git takes"), "{tree}: {}", out.text());
    }

    // Both folders pass for the checkout's: only the per-worktree config tells this one apart.
    write(&fixture.path("r/.git/near/HEAD"), "ref: refs/heads/main\n");
    write(&fixture.path("r/.git/near/commondir"), "..\n");
    let config = format!("[core]\n\tfsmonitor = {monitor}\n");
    write(&fixture.path("r/.git/near/config.worktree"), &config);
    write(&fixture.path("r/near/.git"), "gitdir: ../.git/near\n");
    git(
        &fixture.path("r"),
        &["config", "extensions.worktreeConfig", "true"],
    );
    let _ = fs::remove_file(&marker);
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("r/near"))
        .env("HOME", fixture.path("home"))
        .env("VERIFY_SANDBOX", "off");
    let out = run(&mut command, "");
    assert!(!marker.exists(), "{}", out.text());
    assert!(out.stderr.contains("worktreeConfig"), "{}", out.text());
    git(
        &fixture.path("r"),
        &["config", "--unset", "extensions.worktreeConfig"],
    );

    let refused = |tree: &str, said: &str| {
        let _ = fs::remove_file(&marker);
        let mut command = hook("verify");
        command
            .current_dir(fixture.path(tree))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert!(!marker.exists(), "{tree}: {}", out.text());
        assert!(out.stderr.contains(said), "{tree}: {}", out.text());
    };
    let plant = |tree: &str| {
        let dir = fixture.path(tree);
        write(&dir.join("file"), "x\n");
        git(&dir, &["init", "-q"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-qm", "planted"]);
        git(&dir, &["config", "core.fsmonitor", &monitor]);
    };
    write(&fixture.path("r/broken/.git"), "gitdir: nowhere\n");
    refused("r/broken", "git finds no repository");

    // A worktree kept elsewhere is a checkout with no profile too, whatever was planted in it.
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
    let profile = fixture.path("wt/.claude/project.env");
    let _ = fs::remove_file(&profile);
    write(&fixture.path("wt/sub/.claude/project.env"), "");
    plant("wt/sub");
    refused("wt/sub", "git takes");

    // Kept elsewhere, the worktree's `.git` is a file: its per-worktree config is refused too.
    git(
        &fixture.path("r"),
        &["config", "extensions.worktreeConfig", "true"],
    );
    write(
        &fixture.path("r/.git/worktrees/wt/config.worktree"),
        &config,
    );
    refused("wt", "worktreeConfig");
    git(
        &fixture.path("r"),
        &["config", "--unset", "extensions.worktreeConfig"],
    );

    // A link out of the checkout leads to a folder whose ancestors do not hold it. `PWD` does.
    plant("outside/planted");
    symlink(fixture.path("outside/planted"), fixture.path("r/out-link")).expect("link");
    let _ = fs::remove_file(&marker);
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("r/out-link"))
        .env("PWD", fixture.path("r/out-link"))
        .env("HOME", fixture.path("home"))
        .env("VERIFY_SANDBOX", "off");
    let out = run(&mut command, "");
    assert!(!marker.exists(), "{}", out.text());
    assert!(out.stderr.contains("leaves the checkout"), "{}", out.text());

    // Entered through a link to a subfolder, the checkout is in no textual ancestor of `PWD`.
    fs::create_dir_all(fixture.path("r/pkg/app")).expect("make the subfolder");
    symlink(fixture.path("r/pkg/app"), fixture.path("app")).expect("link");
    symlink(
        fixture.path("outside/planted"),
        fixture.path("r/pkg/app/sub"),
    )
    .expect("link");
    // And a link to a worktree kept elsewhere leaves it: only `.worktrees` may.
    symlink(fixture.path("wt"), fixture.path("r/wt-link")).expect("link");
    // A link that stays in the planted repository does not excuse the one that led there.
    symlink(".", fixture.path("outside/planted/here")).expect("link");
    // A shortcut from outside any checkout meets its link out only inside its target, whether the
    // link is the folder itself or one above it.
    symlink(fixture.path("r/pkg/app/sub"), fixture.path("short")).expect("link");
    symlink(fixture.path("outside"), fixture.path("r/via")).expect("link");
    symlink(fixture.path("r/via/planted"), fixture.path("deep")).expect("link");
    for tree in ["app/sub", "r/wt-link", "r/out-link/here", "short", "deep"] {
        let mut command = hook("verify");
        command
            .current_dir(fixture.path(tree))
            .env("PWD", fixture.path(tree))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert!(!marker.exists(), "{tree}: {}", out.text());
        assert!(
            out.stderr.contains("leaves the checkout"),
            "{tree}: {}",
            out.text()
        );
    }

    // A link named `.worktrees` leads out too, to what is no worktree of this repository.
    symlink(fixture.path("outside"), fixture.path("r/.worktrees")).expect("link");
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("r/.worktrees/planted"))
        .env("PWD", fixture.path("r/.worktrees/planted"))
        .env("HOME", fixture.path("home"))
        .env("VERIFY_SANDBOX", "off");
    let out = run(&mut command, "");
    assert!(!marker.exists(), "{}", out.text());
    assert!(out.stderr.contains("leaves the checkout"), "{}", out.text());
    fs::remove_file(fixture.path("r/.worktrees")).expect("unlink");

    // With no profile anywhere above, the outermost repository counts.
    fs::remove_file(fixture.path("r/.claude/project.env")).expect("remove");
    plant("r/plain");
    refused("r/plain", "git takes");

    // A checkout with no profile is still left, where what the link leads to is none either.
    let _ = fs::remove_file(&marker);
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("r/out-link"))
        .env("PWD", fixture.path("r/out-link"))
        .env("HOME", fixture.path("home"))
        .env("VERIFY_SANDBOX", "off");
    let out = run(&mut command, "");
    assert!(!marker.exists(), "{}", out.text());
    assert!(out.stderr.contains("leaves the checkout"), "{}", out.text());

    // git follows a `commondir` even in a `.git` folder, where it writes none.
    write(&fixture.path("r/.claude/project.env"), "");
    let other = fixture.path("r/.git/x");
    git(&fixture.path(""), &["init", "-q", "--bare", "r/.git/x"]);
    git(&other, &["config", "core.bare", "false"]);
    git(&other, &["config", "core.fsmonitor", &monitor]);
    write(&fixture.path("r/redirected/.git"), "gitdir: ../.git/x\n");
    write(&fixture.path("r/.git/commondir"), "x\n");
    refused("r/redirected", "commondir");
}

/// What shares the repository of the checkout above it, or is above none, verifies as before.
#[test]
fn verifies_from_a_subfolder_of_what_is_not_planted() {
    let fixture = Fixture::new("subfolders", "TEST_CMD=\"true\"\n");
    write(&fixture.path("r/docs/page"), "x\n");
    write(
        &fixture.path("r/.gitignore"),
        "out.log\n.worktrees\nalias\n",
    );
    fixture.commit();
    let r = fixture.path("r");
    git(&fixture.path(""), &["init", "-q", "lib"]);
    write(&fixture.path("lib/docs/page"), "x\n");
    git(&fixture.path("lib"), &["add", "-A"]);
    git(&fixture.path("lib"), &["commit", "-qm", "lib"]);
    // Laid out by hand: `git submodule` is a script, which verify's sandbox does not give git.
    fs::create_dir(r.join(".git/modules")).expect("modules");
    let separate = "--separate-git-dir=r/.git/modules/mod";
    git(
        &fixture.path(""),
        &["clone", "-q", separate, "lib", "r/mod"],
    );
    git(&r.join("mod"), &["config", "core.worktree", "../../../mod"]);
    write(
        &fixture.path("r/.gitmodules"),
        "[submodule \"mod\"]\n\tpath = mod\n\turl = ../lib\n",
    );
    fixture.commit();
    git(&r, &["worktree", "add", "-q", ".worktrees/x"]);
    git(&r, &["worktree", "add", "-q", "../wt"]);
    git(
        &fixture.path(""),
        &["clone", "-q", "--separate-git-dir=store", "r", "sep"],
    );

    let verifies = |tree: &str| {
        let mut command = hook("verify");
        command
            .current_dir(fixture.path(tree))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert_eq!(out.code, 0, "{tree}: {}", out.text());
    };
    for tree in ["r/docs", "r/.worktrees/x/docs", "wt/docs", "sep/docs"] {
        verifies(tree);
    }
    // A `PWD` through a link stands: one that stays in its checkout, or leads to it.
    symlink("docs", r.join("alias")).expect("link");
    symlink("r", fixture.path("to-r")).expect("link");
    let verifies_as = |tree: &str, pwd: &str| {
        let mut command = hook("verify");
        command
            .current_dir(fixture.path(tree))
            .env("PWD", fixture.path(pwd))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert_eq!(out.code, 0, "{tree} as {pwd}: {}", out.text());
    };
    for tree in ["r/alias", "to-r/docs"] {
        verifies_as(tree, tree);
    }
    // A repository that only holds the link, as a home folder of dotfiles does, is not left.
    git(&fixture.path(""), &["init", "-q", "dots"]);
    symlink(&r, fixture.path("dots/proj")).expect("link");
    verifies_as("r", "dots/proj");
    // A `PWD` that does not name the folder is not read.
    verifies_as("wt", "r");
    // `.worktrees` may itself be a link.
    fs::rename(r.join(".worktrees"), fixture.path("far")).expect("move");
    symlink(fixture.path("far"), r.join(".worktrees")).expect("link");
    verifies_as("r/.worktrees/x", "r/.worktrees/x");
    // A submodule is another repository, with a config of its own.
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("r/mod/docs"))
        .env("HOME", fixture.path("home"))
        .env("VERIFY_SANDBOX", "off");
    let out = run(&mut command, "");
    assert!(out.stderr.contains("git takes"), "{}", out.text());

    // Above a checkout, a repository with no profile or a profile with no repository is none.
    git(&fixture.path(""), &["init", "-q"]);
    verifies("r/docs");
    fs::remove_dir_all(fixture.path(".git")).expect("remove");
    write(&fixture.path(".claude/project.env"), "");
    verifies("r/docs");
}

/// git names `apart` the main checkout of `apart/.git`, so `verify` cannot find the project's
/// commands there, whatever else the folder holds.
#[test]
fn refuses_a_git_dir_kept_apart_that_would_hide_the_commands() {
    let fixture = Fixture::new("apart", "TEST_CMD=\"false\"\n");
    fs::create_dir(fixture.path("apart")).expect("make the folder");
    let apart = format!(
        "--separate-git-dir={}",
        fixture.path("apart/.git").display()
    );
    git(
        &fixture.path(""),
        &["clone", "-q", apart.as_str(), "r", "sep"],
    );
    git(&fixture.path("sep"), &["worktree", "add", "-q", "../wt"]);

    // Beside the git dir, other files change nothing.
    write(&fixture.path("apart/notes"), "x\n");
    for tree in ["sep", "wt"] {
        let mut command = hook("verify");
        command
            .current_dir(fixture.path(tree))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert_eq!(out.code, 1, "{tree}: {}", out.text());
        assert!(
            out.stderr.contains("commands would run"),
            "{tree}: {}",
            out.text()
        );
    }

    // What the message says to do: the project's own command, `false`, then runs.
    let moved = format!("--separate-git-dir={}", fixture.path("store").display());
    git(&fixture.path("sep"), &["init", "-q", moved.as_str()]);
    git(&fixture.path("sep"), &["worktree", "repair", "../wt"]);
    for tree in ["sep", "wt"] {
        let mut command = hook("verify");
        command
            .current_dir(fixture.path(tree))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert!(
            out.stderr.contains("verify: red: false"),
            "{tree}: {}",
            out.text()
        );
    }
}

/// Runs `verify` in the fixture's worktree `wt`, with no sandbox.
fn verify_wt(fixture: &Fixture) -> Output {
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("wt"))
        .env("HOME", fixture.path("home"))
        .env("VERIFY_SANDBOX", "off");
    run(&mut command, "")
}

/// Asserts that `verify`, run from `wt`, stops and names the main checkout's profile.
fn assert_names_the_unread_profile(fixture: &Fixture) {
    let out = verify_wt(fixture);
    assert_eq!(out.code, 1, "{}", out.text());
    let profile = fixture.path("r/.claude/project.env").display().to_string();
    assert!(out.stderr.contains(&profile), "{}", out.text());
}

#[test]
fn refuses_a_profile_that_is_not_utf_8_and_takes_an_empty_one() {
    let fixture = Fixture::new("latin-1", "TEST_CMD=\"false\"\n");
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
    let profile = fixture.path("r/.claude/project.env");
    fs::write(&profile, b"# caf\xe9\nTEST_CMD=\"false\"\n").expect("write");
    assert_names_the_unread_profile(&fixture);

    write(&profile, "");
    let out = verify_wt(&fixture);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
#[allow(unsafe_code)]
fn refuses_a_profile_it_may_not_open() {
    // Root opens it anyway.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let fixture = Fixture::new("unopenable", "TEST_CMD=\"false\"\n");
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
    let profile = fixture.path("r/.claude/project.env");
    fs::set_permissions(&profile, fs::Permissions::from_mode(0o000)).expect("chmod");
    assert_names_the_unread_profile(&fixture);
}

/// A `commondir` in the main checkout's `.git` names another repository, whose branch has no
/// profile. `verify` refuses it from a linked worktree outside `.worktrees/` too.
#[test]
fn reads_what_the_main_checkout_commits_past_a_planted_commondir() {
    let fixture = Fixture::new("redirected", "TEST_CMD=\"false\"\n");
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
    git(&fixture.path(""), &["clone", "-q", "r", "decoy"]);
    git(&fixture.path("decoy"), &["rm", "-q", ".claude/project.env"]);
    git(&fixture.path("decoy"), &["commit", "-qm", "without"]);
    // The main repository holds the decoy's objects too, so git could read its branch there.
    git(&fixture.path("r"), &["fetch", "-q", "../decoy"]);
    fs::remove_file(fixture.path("r/.claude/project.env")).expect("remove");
    let decoy = fixture.path("decoy/.git").display().to_string();
    write(&fixture.path("r/.git/commondir"), &format!("{decoy}\n"));
    let out = verify_wt(&fixture);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("commondir"), "{}", out.text());
}

/// A worktree under `.worktrees/` is refused too, where git would read a bare path from the
/// worktree's place, and a folder where the profile goes is no profile.
#[test]
fn refuses_the_missing_commands_from_a_worktree_inside_the_main_checkout() {
    let fixture = Fixture::new("nested", "TEST_CMD=\"false\"\n");
    git(
        &fixture.path("r"),
        &["worktree", "add", "-q", ".worktrees/x"],
    );
    let refused = || {
        let mut command = hook("verify");
        command
            .current_dir(fixture.path("r/.worktrees/x"))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_SANDBOX", "off");
        let out = run(&mut command, "");
        assert_eq!(out.code, 1, "{}", out.text());
        assert!(out.stderr.contains("commands would run"), "{}", out.text());
    };
    fs::remove_file(fixture.path("r/.claude/project.env")).expect("remove");
    refused();
    write(&fixture.path("r/.claude/project.env/keep"), "x\n");
    refused();
}

/// A partial clone that lacks the tree of the main checkout's `HEAD`: `verify` stops, and asks
/// the remote for nothing.
#[test]
fn refuses_what_it_cannot_read_of_the_main_checkout_and_fetches_nothing() {
    let fixture = Fixture::new("partial", "TEST_CMD=\"false\"\n");
    let source = fixture.path("r");
    git(&source, &["config", "uploadpack.allowFilter", "true"]);
    git(&source, &["branch", "-q", "old"]);
    write(&source.join("new"), "x\n");
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-qm", "new"]);
    let url = format!("file://{}", source.display());
    git(
        &fixture.path(""),
        &[
            "clone",
            "-q",
            "--no-checkout",
            "--filter=tree:0",
            &url,
            "partial",
        ],
    );
    let partial = fixture.path("partial");
    git(&partial, &["worktree", "add", "-q", "../wt", "origin/old"]);
    let marker = fixture.path("fetched");
    let upload = fixture.path("upload-pack");
    executable(
        &upload,
        &format!("#!/bin/sh\n: >'{}'\nexit 1\n", marker.display()),
    );
    git(
        &partial,
        &[
            "config",
            "remote.origin.uploadpack",
            &upload.display().to_string(),
        ],
    );
    let out = verify_wt(&fixture);
    assert!(!marker.exists(), "fetched: {}", out.text());
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("cannot read"), "{}", out.text());
}

/// The rows of `verify.md`'s table of repositories that no test above covers. Only the branch of
/// `ahead` has a profile.
#[test]
fn takes_and_refuses_each_layout_as_the_page_says() {
    let scratch = Fixture(TempDir::new("layouts"));
    let root = scratch.path("");
    let at = |name: &str| scratch.path(name).display().to_string();
    git(&root, &["init", "-q", "-b", "feature/x", "lib"]);
    write(&scratch.path("lib/page"), "x\n");
    write(&scratch.path("lib/.gitignore"), ".worktrees/\n");
    git(&scratch.path("lib"), &["add", "-A"]);
    git(&scratch.path("lib"), &["commit", "-qm", "lib"]);
    let add = |repository: &str, tree: &str| {
        let branch = tree.replace(['/', '.'], "-");
        git(
            &scratch.path(repository),
            &["worktree", "add", "-q", "-b", &branch, &at(tree)],
        );
    };
    let separate = format!("--separate-git-dir={}", at("store"));
    git(&root, &["clone", "-q", separate.as_str(), "lib", "sep"]);
    git(&root, &["clone", "-q", "--bare", "lib", "bare.git"]);
    git(&root, &["clone", "-q", "--bare", "lib", "dir/.git"]);
    git(&root, &["clone", "-q", "lib", "moved"]);
    write(&scratch.path("elsewhere/page"), "x\n");
    git(
        &scratch.path("moved"),
        &["config", "core.worktree", &at("elsewhere")],
    );
    fs::create_dir(scratch.path("held")).expect("make the folder");
    let held = format!("--separate-git-dir={}", at("held/.git"));
    git(&root, &["clone", "-q", held.as_str(), "lib", "kept"]);
    add("lib", "linked");
    add("sep", "separate-linked");
    add("sep", "sep/.worktrees/x");
    add("bare.git", "bare-linked");
    add("dir/.git", "dir-linked");
    add("moved", "moved-linked");
    // A main checkout whose branch has no profile, with a worktree whose branch has one.
    git(&root, &["clone", "-q", "lib", "behind"]);
    add("behind", "ahead");
    fs::create_dir(scratch.path("ahead/.claude")).expect("make the folder");
    write(
        &scratch.path("ahead/.claude/project.env"),
        "TEST_CMD=\"false\"\n",
    );
    git(&scratch.path("ahead"), &["add", "-A"]);
    git(&scratch.path("ahead"), &["commit", "-qm", "profile"]);

    // A main checkout whose folder lacks the profile its branch commits.
    git(&root, &["clone", "-q", "ahead", "lacking"]);
    add("lacking", "lacking-linked");
    fs::remove_file(scratch.path("lacking/.claude/project.env")).expect("remove");

    let verify_as = |tree: &str, worker: &str| {
        let mut command = hook("verify");
        command
            .env("AGENT_WORKER", worker)
            .current_dir(scratch.path(tree))
            .env("HOME", scratch.path("home"))
            .env("VERIFY_SANDBOX", "off");
        run(&mut command, "")
    };
    let verify = |tree: &str| verify_as(tree, "");
    for tree in [
        "ahead",
        "kept",
        "linked",
        "sep",
        "separate-linked",
        "bare-linked",
        "dir-linked",
        "moved",
        "moved-linked",
    ] {
        let out = verify(tree);
        assert_eq!(out.code, 0, "{tree}: {}", out.text());
        assert!(out.stdout.contains("is green"), "{tree}: {}", out.text());
    }
    // A worker's own run pins no repository.
    let out = verify_as("sep/.worktrees/x", "x");
    assert_eq!(out.code, 0, "as a worker: {}", out.text());
    for (tree, said) in [
        ("moved", "not a git repository"),
        ("dir", "must be run in a work tree"),
    ] {
        let out = verify_as(tree, "x");
        assert!(
            out.stderr.contains(said),
            "{tree} as a worker: {}",
            out.text()
        );
    }
    for (tree, said) in [
        ("sep/.worktrees/x", "is not a directory"),
        ("elsewhere", "not a git repository"),
        ("bare.git", "work tree"),
        ("dir", "commit or drop your changes"),
        ("lacking-linked", "commands would run"),
    ] {
        let out = verify(tree);
        assert_ne!(out.code, 0, "{tree}: {}", out.text());
        assert!(out.stderr.contains(said), "{tree}: {}", out.text());
    }
}

/// Each canary refuses a tool that contains all but what that canary tries.
#[test]
fn every_canary_decides() {
    if inside_verify() {
        return;
    }
    let fixture = Fixture::new("canaries", "TEST_CMD=\": >out.log\"\n");
    executable(
        &fixture.path("stubs/cat"),
        "#!/bin/sh\ncase \"$1\" in */secret) exit 1;; esac\nexec /bin/cat \"$@\"\n",
    );
    let shift = "#!/bin/sh\nwhile [ \"$1\" != bash ]; do shift; done\n";
    let stubs = fixture.path("stubs").display().to_string();
    let tools = [
        (
            "#!/bin/sh\nexit 0\n".to_string(),
            "the canary command failed",
        ),
        (
            format!("{shift}chmod 000 \"$5\"\nexec \"$@\"\n"),
            "it wrote a file outside",
        ),
        (
            format!("{shift}PATH=\"{stubs}:$PATH\" exec \"$@\"\n"),
            "through a link",
        ),
    ];
    for (script, said) in tools {
        let tool = fixture.path("tool/partial");
        executable(&tool, &script);
        let out = fixture.verify(&[("VERIFY_SANDBOX_TOOL", &tool.display().to_string())]);
        assert_eq!(out.code, 1, "{said}: {}", out.text());
        assert!(out.stderr.contains(said), "{said}: {}", out.stderr);
        assert!(!fixture.path("r/out.log").exists(), "branch code ran");
    }
}

#[test]
fn the_network_canary_decides() {
    if inside_verify() {
        return;
    }
    let env = "VERIFY_ALLOWED_DOMAINS=\"a.example\"\nTEST_CMD=\": >out.log\"\n";
    let fixture = Fixture::new("net-canary", env);
    executable(
        &fixture.path("stubs/cat"),
        "#!/bin/sh\ncase \"$1\" in */secret|*/link) exit 1;; esac\nexec /bin/cat \"$@\"\n",
    );
    let tool = fixture.path("tool/files-only");
    let stubs = fixture.path("stubs").display().to_string();
    // It holds the files and no network. $6 is the file outside: a dangling link there takes no
    // write and does not exist.
    let script = format!(
        "#!/bin/sh\nwhile [ \"$1\" != bash ]; do shift; done\nln -s /nonexistent/x \"$6\"\nPATH=\"{stubs}:$PATH\" exec \"$@\"\n"
    );
    executable(&tool, &script);
    let out = fixture.verify(&[("VERIFY_SANDBOX_TOOL", &tool.display().to_string())]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr.contains("it connected to 127.0.0.1"),
        "{}",
        out.stderr
    );
    assert!(!fixture.path("r/out.log").exists(), "branch code ran");
}

#[test]
fn a_word_of_the_list_that_is_no_host_stops_the_run() {
    let env = "VERIFY_ALLOWED_DOMAINS=\"https://a.example\"\nTEST_CMD=\": >out.log\"\n";
    let fixture = Fixture::new("bad-host", env);
    let out = fixture.verify(&[]);
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("which is no host"), "{}", out.stderr);
    assert!(!fixture.path("r/out.log").exists(), "branch code ran");
}

#[test]
fn a_run_with_the_sandbox_off_says_the_list_is_not_enforced() {
    let env = "VERIFY_ALLOWED_DOMAINS=\"a.example\"\nTEST_CMD=\":\"\n";
    let fixture = Fixture::new("off-list", env);
    let out = fixture.verify(&[("VERIFY_SANDBOX", "off")]);
    let said = "network: VERIFY_ALLOWED_DOMAINS is not enforced";
    assert!(out.stderr.contains(said), "{}", out.stderr);
}

#[test]
fn the_list_is_read_from_where_the_profile_is_trusted() {
    if nested() {
        return;
    }
    let env = "VERIFY_ALLOWED_DOMAINS=\"a.example\"\nTEST_CMD=\":\"\n";
    let fixture = Fixture::new("own-list", env);
    git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
    for (tree, set, source) in [
        ("r", "", "project.env"),
        ("r", " ", "project.env"),
        ("r", "b.example", "the environment"),
        ("wt", "b.example", "project.env"),
    ] {
        let mut command = hook("verify");
        command
            .current_dir(fixture.path(tree))
            .env("HOME", fixture.path("home"))
            .env("VERIFY_ALLOWED_DOMAINS", set);
        let out = run(&mut command, "");
        assert_eq!(out.code, 0, "{tree} {set}: {}", out.text());
        let said = format!("only the hosts of VERIFY_ALLOWED_DOMAINS, from {source}");
        assert!(out.stderr.contains(&said), "{tree} {set}: {}", out.stderr);
    }
    // A file of the main checkout that leaves the key out leaves it to the environment.
    write(&fixture.path("r/.claude/project.env"), "TEST_CMD=\":\"\n");
    let mut command = hook("verify");
    command
        .current_dir(fixture.path("wt"))
        .env("HOME", fixture.path("home"))
        .env("VERIFY_ALLOWED_DOMAINS", "b.example");
    let out = run(&mut command, "");
    assert!(
        out.stderr.contains("from the environment"),
        "{}",
        out.text()
    );
}

#[test]
fn sandbox_run_keeps_the_status_and_kills_what_is_left() {
    let dir = TempDir::new("run-status");
    let late = dir.path().join("late");
    let script = format!(
        "(sleep 1; : >'{}') >/dev/null 2>&1 & exit 103",
        late.display()
    );
    let out = run(hook("sandbox-run").args(["--", "bash", "-c", &script]), "");
    assert_eq!(out.code, 103, "{}", out.text());
    std::thread::sleep(Duration::from_secs(2));
    assert!(!late.exists(), "the leftover ran on");
}

#[test]
fn sandbox_run_hands_on_neither_input_nor_descriptors() {
    let typed = run(hook("sandbox-run").args(["--", "cat"]), "typed");
    assert_eq!((typed.code, typed.stdout.as_str()), (0, ""));

    let dir = TempDir::new("run-descriptor");
    let secret = dir.path().join("secret");
    write(&secret, "secret\n");
    let script = r#"exec 7<"$1"; exec "$0" sandbox-run -- bash -c 'cat <&7'"#;
    let out = Command::new("bash")
        .args(["-c", script, env!("CARGO_BIN_EXE_claude-hooks")])
        .arg(&secret)
        .output()
        .expect("run bash");
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
}

#[test]
fn sandbox_run_forwards_a_signal_to_the_command() {
    let dir = TempDir::new("run-signal");
    let ready = dir.path().join("ready");
    let script = r#"trap 'exit 7' TERM; : >"$0"; sleep 30 & wait"#;
    let mut child = hook("sandbox-run")
        .args(["--", "bash", "-c", script])
        .arg(&ready)
        .spawn()
        .expect("start sandbox-run");
    let started = Instant::now();
    while !ready.exists() {
        assert!(started.elapsed() < Duration::from_secs(60), "never ready");
        std::thread::sleep(Duration::from_millis(20));
    }
    let pid = i32::try_from(child.id()).expect("a pid");
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    assert_eq!(child.wait().expect("wait").code(), Some(7));
}

/// A folder held at a mode, back to 755 when dropped, so that a failed test leaves no folder
/// its scratch directory cannot delete.
struct Shut(PathBuf);

impl Shut {
    fn new(dir: PathBuf, mode: u32) -> Shut {
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).expect("chmod");
        Shut(dir)
    }
}

impl Drop for Shut {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

/// A worker's sandbox also shuts files to the walk for secrets, which the code cannot open either.
#[cfg(target_os = "macos")]
#[test]
fn a_file_the_outer_sandbox_denies_does_not_stop_verify() {
    if nested() {
        return;
    }
    let fixture = Fixture::new("denied", "TEST_CMD=\"true\"\n");
    write(&fixture.path("r/.env.example"), "KEY=\n");
    fixture.commit();
    let tool = fixture.path("tool/nested");
    let refusal =
        "#!/bin/sh\necho 'sandbox-exec: sandbox_apply: Operation not permitted' >&2\nexit 71\n";
    executable(&tool, refusal);
    let denied = fixture.path("r/.env.example").display().to_string();
    let profile = format!("(version 1)(allow default)(deny file-read* (literal \"{denied}\"))");
    let mode = |mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(fixture.path("home"), mode).expect("chmod home");
    };
    fs::remove_dir_all(fixture.path("home/.ssh")).expect("remove the key");
    mode(0o555);

    let mut command = isolated("/usr/bin/sandbox-exec");
    command
        .args(["-p", &profile, env!("CARGO_BIN_EXE_claude-hooks"), "verify"])
        .current_dir(fixture.path("r"))
        .env("HOME", fixture.path("home"))
        .env("VERIFY_SANDBOX_TOOL", tool)
        .env("AGENT_WORKER", "w-1");
    let out = run(&mut command, "");
    mode(0o755);
    assert_eq!(out.code, 0, "{}", out.text());
}

#[test]
fn a_workers_own_run_keeps_to_the_workers_sandbox() {
    if inside_verify() {
        return;
    }
    let fixture = Fixture::new("worker", "TEST_CMD=\"true\"\n");
    let tool = fixture.path("tool/nested");
    // What macOS says of a sandbox started inside another.
    let refusal =
        "#!/bin/sh\necho 'sandbox-exec: sandbox_apply: Operation not permitted' >&2\nexit 71\n";
    executable(&tool, refusal);
    let tool = tool.display().to_string();
    let env = [
        ("VERIFY_SANDBOX_TOOL", tool.as_str()),
        ("AGENT_WORKER", "w-1"),
    ];
    let home_mode = |mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(fixture.path("home"), mode).expect("chmod home");
    };
    let refused = |env: &[(&str, &str)], case: &str| {
        let out = fixture.verify(env);
        assert_eq!(out.code, 1, "{case}: {}", out.text());
    };
    refused(&env, "the key is read and the home folder written");
    home_mode(0o555);
    refused(&env, "the key is read");

    // As a worker's sandbox denies the key folder: it is there, and cannot be listed.
    let restored = Shut::new(fixture.path("home/.ssh"), 0o000);
    let shut = fixture.verify(&env);
    drop(restored);
    assert_eq!(shut.code, 0, "{}", shut.text());
    home_mode(0o755);
    fs::remove_dir_all(fixture.path("home/.ssh")).expect("remove the key");
    refused(&env, "the home folder is written");

    // As a worker's sandbox leaves it: no key to read, and no write to the home folder.
    home_mode(0o555);
    refused(&env[..1], "no worker");
    let open = fixture.not_a_sandbox();
    let leaks = [("VERIFY_SANDBOX_TOOL", open.as_str()), env[1]];
    refused(&leaks, "another failure than nesting");
    let out = fixture.verify(&env);
    home_mode(0o755);
    assert_eq!(out.code, 0, "{}", out.text());
    assert!(out.stderr.contains("sandbox_apply"), "{}", out.stderr);
    assert!(
        out.stdout
            .ends_with("Sandbox: worker sandbox, not verify's.\n"),
        "{}",
        out.stdout
    );
}
