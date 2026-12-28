//! `worker-launch` denies a worker reads of `~/Library/Keychains`. This checks what that relies
//! on, on a throwaway keychain: a read deny on a keychain's folder stops the read of its items.
//! It cannot run inside a sandbox, where macOS starts no second one.
#![cfg(target_os = "macos")]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const SECURITY: &str = "/usr/bin/security";
const SANDBOX: &str = "/usr/bin/sandbox-exec";
const ALLOW: &str = "(version 1)(allow default)";
const PASSWORD: &str = "dummy-password";
const SERVICE: &str = "claude-hooks-keychain-deny-test";
const VALUE: &str = "dummy-item-value";

// A keychain prompt waits for a click, so no child runs for long.
fn run(program: &str, args: &[&str]) -> Output {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(30) {
            child.kill().unwrap();
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

fn security(args: &[&str]) -> String {
    let output = run(SECURITY, args);
    assert!(output.status.success(), "security {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn search_list() -> Vec<String> {
    security(&["list-keychains", "-d", "user"])
        .lines()
        .map(|line| line.trim().trim_matches('"').to_owned())
        .collect()
}

// Puts the user's keychain search list back and removes the throwaway keychain, on a panic too.
struct Throwaway {
    folder: PathBuf,
    list: Vec<String>,
}

impl Drop for Throwaway {
    fn drop(&mut self) {
        let keychain = self.folder.join("dummy.keychain-db");
        run(SECURITY, &["delete-keychain", keychain.to_str().unwrap()]);
        if search_list() != self.list {
            let mut args = vec!["list-keychains", "-d", "user", "-s"];
            args.extend(self.list.iter().map(String::as_str));
            run(SECURITY, &args);
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_read_deny_on_its_folder_stops_the_read_of_a_keychain_item() {
    if !run(SANDBOX, &["-p", ALLOW, "/usr/bin/true"])
        .status
        .success()
    {
        // A skip would pass the CI job that is there to check this.
        assert!(
            std::env::var_os("CI").is_none(),
            "sandbox-exec cannot start on this CI runner"
        );
        // Written to the handle, which the harness does not capture.
        std::io::stderr()
            .write_all(b"SKIPPED keychain_deny: sandbox-exec cannot start here, nothing checked\n")
            .unwrap();
        return;
    }
    let folder = std::env::temp_dir().join(format!("keychain-deny-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    // The profile matches resolved paths, and the temp folder sits behind a link.
    let folder = folder.canonicalize().unwrap();
    let throwaway = Throwaway {
        folder,
        list: search_list(),
    };
    let keychain = throwaway.folder.join("dummy.keychain-db");
    let keychain = keychain.to_str().unwrap();
    security(&["create-keychain", "-p", PASSWORD, keychain]);
    security(&["unlock-keychain", "-p", PASSWORD, keychain]);
    security(&[
        "add-generic-password",
        "-s",
        SERVICE,
        "-a",
        "dummy",
        "-w",
        VALUE,
        "-T",
        SECURITY,
        keychain,
    ]);
    let read = |profile: &str| {
        run(
            SANDBOX,
            &[
                "-p",
                profile,
                SECURITY,
                "find-generic-password",
                "-s",
                SERVICE,
                "-w",
                keychain,
            ],
        )
    };
    let deny = format!(
        "{ALLOW}(deny file-read* (subpath \"{}\"))",
        throwaway.folder.display()
    );
    let printed = |output: &Output| String::from_utf8_lossy(&output.stdout).contains(VALUE);

    let control = read(ALLOW);
    assert!(printed(&control), "the control read failed: {control:?}");
    let denied = read(&deny);
    assert!(
        !denied.status.success() && !printed(&denied),
        "the deny did not stop the read: {denied:?}"
    );
    // The keychain is still readable afterwards, so the deny is what stopped the read above.
    assert!(printed(&read(ALLOW)));
    std::io::stderr()
        .write_all(b"keychain_deny: checked\n")
        .unwrap();
}
