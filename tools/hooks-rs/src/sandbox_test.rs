use super::*;
use std::fs;
use std::os::unix::fs::symlink;

/// A folder of one test, deleted when it ends.
struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("chu-{test}-{}", std::process::id()));
        let _ = remove(&dir);
        fs::create_dir(&dir).expect("make the folder");
        Dir(real(dir))
    }

    fn write(&self, name: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("make the parents");
        fs::write(path, "x\n").expect("write");
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = remove(&self.0);
    }
}

#[test]
fn bwrap_drops_every_capability() {
    let rules = Rules {
        closed: Vec::new(),
        open: Vec::new(),
        writable: Vec::new(),
        locked: Vec::new(),
        hidden: Vec::new(),
    };
    let args = bwrap_args(&rules).join(" ");
    assert!(args.contains("--cap-drop ALL"), "{args}");
}

#[test]
fn name_resolution_follows_its_link() {
    let dir = Dir::new("resolv");
    dir.write("wsl/resolv.conf");
    let link = dir.0.join("resolv.conf");
    symlink("wsl/resolv.conf", &link).expect("link");
    assert!(resolvers(&link).contains(&dir.0.join("wsl/resolv.conf")));
}

#[test]
fn secrets_are_hidden_and_library_files_are_not() {
    let dir = Dir::new("secrets");
    let init = Command::new("git")
        .args(["init", "-q"])
        .arg(&dir.0)
        .status()
        .expect("run git");
    assert!(init.success());
    fs::write(
        dir.0.join(".gitignore"),
        ".env*\nsecrets.*\nvenv/\ndeps/\nvendor/\nconf/\n",
    )
    .expect("write .gitignore");
    let hidden_names = ["secrets.env", "secrets.prod.env", "vendor/.env", "conf/dev"];
    let shown = [
        "venv/lib/site-packages/botocore/credentials.py",
        "deps/credentials.rb",
        "conf/dist/credentials.js",
    ];
    for name in hidden_names.iter().chain(&shown) {
        dir.write(name);
    }
    symlink("conf/dev", dir.0.join(".env")).expect("link inside");
    symlink("/dev/null", dir.0.join(".env.none")).expect("link outside");

    let hidden = live_secrets(&dir.0, "deps").expect("list the secrets");
    for name in hidden_names.iter().chain(&[".env", ".env.none"]) {
        assert!(hidden.contains(&dir.0.join(name)), "{name}: {hidden:?}");
    }
    for name in shown {
        assert!(!hidden.contains(&dir.0.join(name)), "{name}: {hidden:?}");
    }
    assert!(!hidden.contains(&PathBuf::from("/dev/null")), "{hidden:?}");
}

fn rules_of(checkout: &Path, main: &Path) -> Result<Rules, String> {
    rules(&Given {
        checkout,
        git_dirs: &[],
        main: Some(main),
        live: true,
        own: &[],
        reads: "",
        deps: "",
    })
}

#[test]
fn the_main_checkout_is_closed_and_a_claude_link_refused() {
    let dir = Dir::new("rules");
    let checkout = dir.0.join(".worktrees/x");
    let init = Command::new("git")
        .args(["init", "-q"])
        .arg(&checkout)
        .status()
        .expect("run git");
    assert!(init.success());

    let rules = rules_of(&checkout, &dir.0).expect("rules");
    assert!(rules.closed.contains(&dir.0), "{:?}", rules.closed);
    assert!(checkout.join(".claude").is_dir(), "an absent .claude");

    fs::remove_dir(checkout.join(".claude")).expect("remove .claude");
    symlink("../..", checkout.join(".claude")).expect("link");
    assert!(rules_of(&checkout, &dir.0).is_err());
}

#[test]
fn a_path_entry_a_branch_writes_reopens_nothing() {
    let dir = Dir::new("path");
    dir.write("other/tool");
    dir.write("tools/bin/tool");
    fs::create_dir(dir.0.join("co")).expect("make the checkout");
    symlink(dir.0.join("other"), dir.0.join("co/bin")).expect("link");
    let path = std::env::join_paths([dir.0.join("co/bin"), dir.0.join("tools/bin")]);
    let closed = [dir.0.clone()];
    let open = toolchain(&path.expect("join"), &closed, &[dir.0.join("co")]);
    assert!(open.contains(&dir.0.join("tools/bin")), "{open:?}");
    assert!(!open.contains(&dir.0.join("other")), "{open:?}");
}

#[test]
fn no_cargo_home_goes_in_the_main_checkout() {
    let dir = Dir::new("cargo");
    for name in ["main/.worktrees/x", "scratch"] {
        fs::create_dir_all(dir.0.join(name)).expect("make the folder");
    }
    let main = dir.0.join("main");
    let kept = cargo_home(
        &main.join(".worktrees/x"),
        Some(&main),
        Some(&main.join("target")),
        &dir.0.join("scratch"),
    )
    .expect("a cargo home");
    assert!(!kept.starts_with(&main), "{kept:?}");
}

#[test]
fn a_hidden_file_that_moved_is_seen() {
    let dir = Dir::new("pins");
    dir.write("cfg/.env");
    let rules = Rules {
        closed: Vec::new(),
        open: Vec::new(),
        writable: vec![dir.0.clone()],
        locked: Vec::new(),
        hidden: vec![dir.0.join("cfg/.env"), PathBuf::from("/dev/null")],
    };
    let pins = pins(&rules);
    assert_eq!(pins.len(), 1, "{pins:?}");
    assert_eq!(moved(&pins), None);
    fs::rename(dir.0.join("cfg"), dir.0.join("cfg2")).expect("move");
    assert_eq!(moved(&pins), Some(dir.0.join("cfg/.env").as_path()));
    dir.write("cfg/.env");
    assert!(moved(&pins).is_some(), "another file at the path");
}

#[test]
fn a_read_only_folder_is_deleted_and_no_link_followed() {
    let dir = Dir::new("readonly");
    dir.write("scratch/mod/file");
    dir.write("kept/file");
    symlink(dir.0.join("kept"), dir.0.join("scratch/link")).expect("link");
    let shut = |name: &str| {
        let mode = fs::Permissions::from_mode(0o555);
        fs::set_permissions(dir.0.join(name), mode).expect("chmod");
    };
    shut("scratch/mod");
    shut("kept");
    remove(&dir.0.join("scratch")).expect("remove");
    assert!(!dir.0.join("scratch").exists());
    let kept = fs::metadata(dir.0.join("kept")).expect("the link's target");
    assert_eq!(kept.permissions().mode() & 0o777, 0o555);
}

#[test]
fn the_sweep_takes_only_the_runs_a_day_old() {
    let dir = Dir::new("sweep");
    for name in ["chv-old/file", "chv-new/file", "other/file"] {
        dir.write(name);
    }
    let then = SystemTime::now() - std::time::Duration::from_secs(2 * 86_400);
    for name in ["chv-old", "other"] {
        let folder = fs::File::open(dir.0.join(name)).expect("open");
        folder.set_modified(then).expect("age the folder");
    }
    sweep(&dir.0);
    assert!(!dir.0.join("chv-old").exists());
    assert!(dir.0.join("chv-new").exists());
    assert!(dir.0.join("other").exists());
}

#[test]
fn a_signal_from_before_the_command_reaches_it() {
    let mut child = Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .expect("start sleep");
    forward(libc::SIGTERM);
    started(i32::try_from(child.id()).expect("a pid"));
    let status = child.wait().expect("wait");
    GROUP.store(0, Ordering::SeqCst);
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}
