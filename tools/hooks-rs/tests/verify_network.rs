//! Where `project.env` lists hosts, the code `verify` runs reaches them and no other.
mod common;

use common::{git, hook, nested, run, write, Output, TempDir};
use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::PathBuf;

/// Whether no sandbox can be tried: `verify`'s own holds this run, CI's mark or not, or a
/// worker's does.
fn held() -> bool {
    let inside = std::env::var_os("VERIFY_SANDBOXED").is_some();
    if inside {
        std::io::stderr()
            .write_all(b"SKIPPED containment: this run is already inside verify's sandbox\n")
            .expect("say the test is skipped");
    }
    inside || nested()
}

/// A host of this machine that says `said` to each caller: its address.
fn host(said: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let at = listener.local_addr().expect("an address").to_string();
    std::thread::spawn(move || {
        for mut caller in listener.incoming().flatten() {
            let _ = caller.write_all(said.as_bytes());
        }
    });
    at
}

/// A main checkout `r` whose profile is `env`, and its worktree `wt`, which holds the binary of
/// this build and `probe.sh`.
struct Fixture(TempDir);

impl Fixture {
    fn new(test: &str, env: &str, probe: &str) -> Fixture {
        let fixture = Fixture(TempDir::new(test));
        git(fixture.0.path(), &["init", "-q", "-b", "feature/x", "r"]);
        write(&fixture.path("r/.claude/project.env"), env);
        write(&fixture.path("r/.gitignore"), "hooks\ndeps/\nran\n");
        write(&fixture.path("r/lock"), "1\n");
        write(&fixture.path("r/a.ts"), "let a\n");
        write(&fixture.path("r/probe.sh"), probe);
        git(&fixture.path("r"), &["add", "-A"]);
        git(&fixture.path("r"), &["commit", "-qm", "first"]);
        git(&fixture.path("r"), &["worktree", "add", "-q", "../wt"]);
        fs::copy(env!("CARGO_BIN_EXE_claude-hooks"), fixture.path("wt/hooks"))
            .expect("copy the hooks");
        fixture
    }

    /// The canonical path, as the sandbox's rules name it.
    fn path(&self, name: &str) -> PathBuf {
        let root = self.0.path().canonicalize().expect("the scratch directory");
        root.join(name)
    }

    fn verify(&self) -> Output {
        let mut command = hook("verify");
        command
            .current_dir(self.path("wt"))
            .env("HOME", self.path("home"));
        run(&mut command, "")
    }
}

/// The lines of a probe that stops at the first way out it finds.
fn reaching(listed: &str, unlisted: &str) -> String {
    format!(
        r#"escaped() {{ echo "ESCAPED: $1" >&2; exit 1; }}
for name in HTTP_PROXY http_proxy https_proxy; do [ "${{!name}}" = "$HTTPS_PROXY" ] || escaped "$name"; done
for name in NO_PROXY no_proxy; do [ "${{!name}}" = localhost,127.0.0.1,::1 ] || escaped "$name"; done
[ "$(./hooks sandbox-net probe proxy {listed})" = listed ] || escaped listed-host-refused
./hooks sandbox-net probe direct {listed} && escaped direct
./hooks sandbox-net probe proxy {unlisted} && escaped unlisted
: >ran
"#
    )
}

#[test]
fn an_install_and_a_gate_reach_the_listed_host_alone() {
    if held() {
        return;
    }
    let (listed, unlisted) = (host("listed"), host("unlisted"));
    for (test, keys) in [
        (
            "net-install",
            "INSTALL_CMD=\"bash probe.sh && mkdir -p deps\"\nDEPS_LOCKFILES=\"lock\"\nDEPS_DIRS=\"deps\"\nSOURCE_EXTENSIONS=\"ts\"\n",
        ),
        ("net-gate", "TEST_CMD=\"bash probe.sh\"\n"),
    ] {
        let env = format!("VERIFY_ALLOWED_DOMAINS=\"{listed}\"\n{keys}");
        let fixture = Fixture::new(test, &env, &reaching(&listed, &unlisted));
        // The branch's own list is not the one that holds.
        let theirs = format!("VERIFY_ALLOWED_DOMAINS=\"{listed} {unlisted}\"\n{keys}");
        write(&fixture.path("wt/.claude/project.env"), &theirs);
        git(&fixture.path("wt"), &["commit", "-qam", "list another host"]);

        let out = fixture.verify();
        assert_eq!(out.code, 0, "{test}: {}", out.text());
        assert!(fixture.path("wt/ran").is_file(), "{test}: {}", out.text());
        let said = "only the hosts of VERIFY_ALLOWED_DOMAINS, from project.env";
        assert!(out.stderr.contains(said), "{}", out.text());
    }
}

/// On Linux the command runs behind the relay, which must leave it its own status and signals.
#[test]
fn a_red_gate_stays_red_with_a_list() {
    if held() {
        return;
    }
    for (test, probe) in [("net-exit", "exit 7\n"), ("net-signal", "kill -TERM $$\n")] {
        let env = "VERIFY_ALLOWED_DOMAINS=\"a.example\"\nTEST_CMD=\"bash probe.sh\"\n";
        let out = Fixture::new(test, env, probe).verify();
        assert_eq!(out.code, 1, "{test}: {}", out.text());
        assert!(out.stderr.contains("verify: red"), "{test}: {}", out.text());
    }
}

/// In a network of its own, so that only the proxy's answer is left to fail the canary.
#[cfg(target_os = "linux")]
#[test]
fn the_canary_refuses_a_proxy_that_carries_an_unlisted_host() {
    use std::io::Read;
    use std::os::unix::net::UnixListener;
    if held() {
        return;
    }
    let folder = TempDir::new("net-fake");
    let socket = folder.path().join("proxy");
    let listener = UnixListener::bind(&socket).expect("bind the fake proxy");
    std::thread::spawn(move || {
        for mut caller in listener.incoming().flatten() {
            let _ = caller.read(&mut [0; 1024]);
            let _ = caller.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n");
        }
    });
    let exe = env!("CARGO_BIN_EXE_claude-hooks");
    // `/run` holds the sockets that resolve a name outside the network.
    let out = std::process::Command::new("bwrap")
        .args([
            "--unshare-net",
            "--dev-bind",
            "/",
            "/",
            "--tmpfs",
            "/run",
            "--",
        ])
        .args([exe, "sandbox-net", "relay"])
        .arg(&socket)
        .args([
            "47128",
            "--",
            exe,
            "sandbox-net",
            "probe",
            "canary",
            "127.0.0.1:1",
        ])
        .env("HTTPS_PROXY", "http://127.0.0.1:47128")
        .output()
        .expect("run bwrap");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("answered an unlisted host"), "{out:?}");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn no_unix_or_abstract_socket_of_the_host_is_reached() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};
    if held() {
        return;
    }
    let listed = host("listed");
    let name = format!("chn-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(&name).expect("an abstract name");
    let _abstract = UnixListener::bind_addr(&address).expect("bind the abstract socket");

    // In a folder the sandbox reopens, so only the mask keeps the code from its socket.
    let open = TempDir::new("net-open");
    let open = open.path().canonicalize().expect("the folder");
    write(&open.join("seen"), "seen\n");
    let socket = open.join("s");
    let _unix = UnixListener::bind(&socket).expect("bind the socket");
    // The host still lists a socket whose path is a folder now: it is none to mask.
    let stale = open.join("stale");
    let _stale = UnixListener::bind(&stale).expect("bind the stale socket");
    fs::remove_file(&stale).expect("unlink it");
    fs::create_dir(&stale).expect("a folder in its place");

    let socket = socket.display();
    let probe = format!(
        r#"escaped() {{ echo "ESCAPED: $1" >&2; exit 1; }}
cat '{}/seen' || escaped folder-closed
./hooks sandbox-net probe abstract {name} && escaped abstract
./hooks sandbox-net probe unix '{socket}' && escaped unix
[ -e /var/lib/dpkg/status ] && escaped var-open
for s in /tmp/chv-net-*/proxy; do if [ -S "$s" ]; then echo "${{s%/proxy}}"; fi; done >ran
[ -s ran ] || escaped no-proxy-folder
"#,
        open.display()
    );
    let env = format!(
        "VERIFY_ALLOWED_DOMAINS=\"{listed}\"\nVERIFY_ALLOWED_READS=\"{}\"\nTEST_CMD=\"bash probe.sh\"\n",
        open.display()
    );
    let fixture = Fixture::new("net-sockets", &env, &probe);
    let out = fixture.verify();
    assert_eq!(out.code, 0, "{}", out.text());
    let proxy = fs::read_to_string(fixture.path("wt/ran")).expect("the proxy's folder");
    let proxy = proxy.trim();
    // This run's own alone: another's socket is masked, so it is none.
    assert_eq!(proxy.lines().count(), 1, "{proxy}");
    assert!(proxy.starts_with("/tmp/chv-net-"), "{proxy}");
    assert!(!std::path::Path::new(proxy).exists(), "{proxy} is left");
}
