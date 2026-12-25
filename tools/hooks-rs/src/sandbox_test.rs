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
