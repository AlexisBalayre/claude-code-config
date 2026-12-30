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

fn nothing() -> Rules {
    Rules {
        closed: Vec::new(),
        open: Vec::new(),
        writable: Vec::new(),
        locked: Vec::new(),
        hidden: Vec::new(),
        net: None,
    }
}

fn listed() -> Rules {
    Rules {
        net: Some(Net {
            port: 4321,
            exe: "/opt/hooks".into(),
            proxy: Some("/tmp/proxy".into()),
            scratch: "/tmp/scratch".into(),
        }),
        ..nothing()
    }
}

#[test]
fn no_argument_holds_the_proxy_password() {
    let dir = Dir::new("password");
    let mut folder = None;
    let net = start_proxy(Vec::new(), &dir.0, &mut folder).expect("a proxy");
    let url = std::env::var(PROXY_URL).expect("an address");
    let held = url.strip_prefix("http://verify:").expect("a user");
    let (password, _) = held.split_once('@').expect("a password");
    assert_eq!(password.len(), 32, "{url}");
    let rules = Rules {
        net: Some(net),
        ..nothing()
    };
    let words = prefix("tool".into(), &rules, &dir.0, &dir.0, None).expect("words");
    assert!(words.iter().any(|word| word.starts_with("NO_PROXY=")));
    for word in &words {
        assert!(!word.contains(password), "{word}");
    }
    if let Some(folder) = folder {
        fs::remove_dir_all(folder).expect("remove the proxy's folder");
    }
}

#[test]
fn a_listed_run_reaches_the_sockets_of_its_scratch_folder_alone() {
    let text = profile(&Rules {
        writable: vec!["/work".into()],
        ..listed()
    });
    let socket = |path: &str| format!("(remote unix-socket (subpath \"{path}\"))");
    assert!(text.contains(&socket("/tmp/scratch")), "{text}");
    assert!(!text.contains(&socket("/work")), "{text}");
    for rule in [
        "(deny network-inbound (local ip \"*:*\"))",
        "(allow network-inbound (local ip \"localhost:*\"))",
    ] {
        assert!(text.contains(rule), "{text}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_listed_run_closes_where_daemons_keep_sockets() {
    let dir = Dir::new("daemons");
    git_in(&dir.0, &["init", "-q", "main"]);
    let main = super::real(dir.0.join("main"));
    let mut rules = rules(&main, &[], Some(&main), false, &[], "", "", true).expect("rules");
    let open = super::rules(&main, &[], Some(&main), false, &[], "", "", false).expect("rules");
    for daemons in ["/var", "/srv"] {
        assert!(!open.closed.contains(&super::real(daemons)), "{daemons}");
        let closed = super::real(daemons);
        assert!(rules.closed.contains(&closed), "{:?}", rules.closed);
    }
    restrict(&mut rules, listed().net.expect("a list"));
    let resolving = resolvers(Path::new("/etc/resolv.conf"));
    assert!(resolving.iter().all(|path| !rules.open.contains(path)));
}

#[test]
fn an_unlisted_run_keeps_the_network() {
    let args = bwrap_args(&nothing()).join(" ");
    assert!(!args.contains("--unshare-net"), "{args}");
    let profile = profile(&nothing());
    assert!(profile.contains("com.apple.trustd"), "{profile}");
    assert!(profile.contains("mDNSResponder"), "{profile}");
    assert!(!profile.contains("(deny network-outbound)\n"), "{profile}");
}

#[test]
fn a_listed_run_has_the_proxy_alone() {
    assert!(bwrap_args(&listed()).contains(&"--unshare-net".to_string()));
    let profile = profile(&listed());
    assert!(!profile.contains("trustd"), "{profile}");
    assert!(!profile.contains("mDNSResponder"), "{profile}");
    assert!(profile.contains("(deny network-outbound)\n"), "{profile}");
    assert!(profile.contains("localhost:4321"), "{profile}");
}

#[test]
fn a_socket_path_is_read_from_the_kernel_table() {
    let table = "Num       RefCount Protocol Flags    Type St Inode Path\n\
        ffff: 00000002 00000000 00010000 0001 01 100 /run/a b.sock\n\
        ffff: 00000002 00000000 00010000 0001 01    7 @abstract\n\
        ffff: 00000002 00000000 00010000 0001 01    8 relative.sock\n\
        ffff: 00000003 00000000 00000000 0001 03    9\n";
    assert_eq!(bound_paths(table).collect::<Vec<_>>(), ["/run/a b.sock"]);
}

#[test]
fn bwrap_drops_every_capability() {
    let args = bwrap_args(&nothing()).join(" ");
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
    let hidden_names = [
        "secrets.env",
        "secrets.prod.env",
        "vendor/.env",
        "conf/dev",
        "conf/credentials.py",
        "conf/.env.d/plain",
    ];
    let shown = [
        "venv/lib/site-packages/botocore/credentials.py",
        "deps/credentials.rb",
    ];
    for name in hidden_names.iter().chain(&shown) {
        dir.write(name);
    }
    symlink("conf/dev", dir.0.join(".env")).expect("link inside");
    symlink("/dev/null", dir.0.join(".env.none")).expect("link outside");

    let hidden = live_secrets(&dir.0, "deps", &[]).expect("list the secrets");
    for name in hidden_names.iter().chain(&[".env", ".env.none"]) {
        assert!(hidden.contains(&dir.0.join(name)), "{name}: {hidden:?}");
    }
    for name in shown {
        assert!(!hidden.contains(&dir.0.join(name)), "{name}: {hidden:?}");
    }
    assert!(!hidden.contains(&PathBuf::from("/dev/null")), "{hidden:?}");
}

fn git_in(dir: &Path, args: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.email=a@b.invalid", "-c", "user.name=a"])
        .args(args)
        .status()
        .expect("run git");
    assert!(done.success(), "{args:?}");
}

/// Git's own list of what it does not track enters none of these.
#[test]
fn a_secret_git_does_not_list_is_hidden() {
    let dir = Dir::new("unlisted");
    git_in(&dir.0, &["init", "-q"]);
    for name in ["nested/.env", "link/.env", "sub/.env", "shut/.env"] {
        dir.write(name);
    }
    git_in(&dir.0, &["init", "-q", "nested"]);
    dir.write("link/.git");
    dir.write("sub/credentials/tracked");
    dir.write("sub/credentials/key");
    git_in(&dir.0, &["add", "-f", "sub/credentials/tracked"]);
    let commit = "160000,1111111111111111111111111111111111111111,link";
    git_in(&dir.0, &["update-index", "--add", "--cacheinfo", commit]);

    let hidden = live_secrets(&dir.0, "", &[]).expect("list the secrets");
    for name in [
        "nested/.env",
        "link/.env",
        "sub/.env",
        "sub/credentials/key",
    ] {
        assert!(hidden.contains(&dir.0.join(name)), "{name}: {hidden:?}");
    }
    let tracked = dir.0.join("sub/credentials/tracked");
    assert!(!hidden.contains(&tracked), "{hidden:?}");

    // The code could open either again, so neither passes for a folder with no secret.
    for mode in [0o000, 0o444] {
        let set = |mode| {
            let mode = fs::Permissions::from_mode(mode);
            fs::set_permissions(dir.0.join("shut"), mode).expect("chmod");
        };
        set(mode);
        let listed = live_secrets(&dir.0, "", &[]);
        set(0o755);
        assert!(listed.is_err(), "{mode:o}: {listed:?}");
    }
}

#[test]
fn a_folder_above_a_hidden_file_is_mounted_before_the_locked_ones() {
    let dir = Dir::new("above");
    dir.write("a/b/.env");
    dir.write(".claude/.env");
    let at = |name: &str| dir.0.join(name);
    let rules = Rules {
        closed: Vec::new(),
        open: Vec::new(),
        writable: vec![dir.0.clone()],
        locked: vec![at(".claude")],
        hidden: vec![at("a/b/.env"), at(".claude/.env")],
        net: None,
    };
    let args = bwrap_args(&rules);
    let place = |flag: &str, path: PathBuf| {
        let path = path.to_string_lossy().into_owned();
        args.windows(2)
            .position(|words| words == [flag, path.as_str()])
            .unwrap_or_else(|| panic!("no {flag} {path}: {args:?}"))
    };
    let locked = place("--ro-bind", at(".claude"));
    for name in ["a", "a/b", ".claude"] {
        assert!(place("--bind", at(name)) < locked, "{name}");
    }
}

/// `alias` leads to the folder that holds the checkout, as a link in a home folder may.
#[test]
fn a_path_entry_through_a_link_is_the_branchs() {
    let dir = Dir::new("hops");
    dir.write("real/co/file");
    dir.write("home/tool");
    let checkout = dir.0.join("real/co");
    symlink("real", dir.0.join("alias")).expect("link the parent");
    symlink("build/bin", checkout.join("dangling")).expect("link");
    symlink(dir.0.join("home"), checkout.join("out")).expect("link");
    symlink(dir.0.join("alias/co/dangling"), dir.0.join("linked")).expect("link");
    let roots = [checkout];
    for entry in [
        "alias/co/missing",
        "alias/co/dangling",
        "alias/co/out",
        "linked",
    ] {
        assert!(under(&dir.0.join(entry), &roots), "{entry}");
    }
    assert!(!under(&dir.0.join("home"), &roots));
    symlink("loop", dir.0.join("loop")).expect("link to itself");
    assert!(under(&dir.0.join("loop"), &roots), "a loop");
}

/// On a disk that folds case, as macOS's does, `co` names the folder `Co`.
#[cfg(target_os = "macos")]
#[test]
fn a_path_entry_in_another_case_is_the_branchs() {
    let dir = Dir::new("case");
    dir.write("Co/bin/tool");
    dir.write("home/tool");
    symlink(dir.0.join("home"), dir.0.join("Co/out")).expect("link");
    let roots = [dir.0.join("Co")];
    for entry in ["co/bin", "co/missing", "co/out", "co/out/missing"] {
        assert!(under(&dir.0.join(entry), &roots), "{entry}");
    }
    assert!(linked(&dir.0.join("co/out"), &roots));
}

/// An editor saves a file by renaming another over it, which `sandbox-exec`'s rules still cover.
#[cfg(target_os = "macos")]
#[test]
fn a_saved_hidden_file_has_not_moved() {
    let dir = Dir::new("saved");
    dir.write("cfg/.env");
    let pins = run_pins(&Rules {
        closed: Vec::new(),
        open: Vec::new(),
        writable: vec![dir.0.clone()],
        locked: Vec::new(),
        hidden: vec![dir.0.join("cfg/.env")],
        net: None,
    });
    dir.write("cfg/new");
    fs::rename(dir.0.join("cfg/new"), dir.0.join("cfg/.env")).expect("save");
    assert_eq!(moved(&pins), None);
}

/// `bwrap` mounts over an inode, which another file at the path does not have.
#[cfg(target_os = "linux")]
#[test]
fn a_saved_hidden_file_has_moved() {
    let dir = Dir::new("replaced");
    dir.write("cfg/.env");
    let pins = run_pins(&Rules {
        closed: Vec::new(),
        open: Vec::new(),
        writable: vec![dir.0.clone()],
        locked: Vec::new(),
        hidden: vec![dir.0.join("cfg/.env")],
        net: None,
    });
    dir.write("cfg/new");
    fs::rename(dir.0.join("cfg/new"), dir.0.join("cfg/.env")).expect("save");
    assert!(moved(&pins).is_some());
}

/// `git worktree remove` takes the admin dir, which no step can write: a rename leaves it.
#[test]
fn a_removed_worktree_has_not_moved_and_a_renamed_one_has() {
    let dir = Dir::new("removed");
    git_in(&dir.0, &["init", "-q", "main"]);
    let main = super::real(dir.0.join("main"));
    git_in(&main, &["commit", "-q", "--allow-empty", "-m", "base"]);
    for tree in ["gone", "inner", "holder/deep"] {
        git_in(&main, &["worktree", "add", "-q", tree]);
    }
    let rules = rules(&main, &[], Some(&main), false, &[], "", "", false).expect("rules");
    let pins = run_pins(&rules);
    assert_eq!(pins.len(), 3, "{pins:?}");

    git_in(&main, &["worktree", "remove", "gone"]);
    assert_eq!(moved(&pins), None);
    // Something else at its path is looked at.
    symlink("inner", main.join("gone")).expect("link");
    assert_eq!(moved(&pins), Some(main.join("gone").as_path()));
    fs::remove_file(main.join("gone")).expect("unlink");
    for (from, pinned) in [("inner", "inner"), ("holder", "holder/deep")] {
        fs::rename(main.join(from), main.join("elsewhere")).expect("move");
        assert_eq!(moved(&pins), Some(main.join(pinned).as_path()));
        fs::rename(main.join("elsewhere"), main.join(from)).expect("move back");
    }

    // An admin dir that a step can remove proves nothing.
    git_in(&main, &["worktree", "add", "-q", "forged"]);
    let (fake, tree) = (main.join("fake"), main.join("forged"));
    fs::create_dir(&fake).expect("make the admin dir");
    let back = format!("{}/.git\n", tree.display());
    fs::write(fake.join("gitdir"), back).expect("point back");
    let named = format!("gitdir: {}/.git/../fake\n", main.display());
    fs::write(tree.join(".git"), named).expect("point");
    let rules = super::rules(&main, &[], Some(&main), false, &[], "", "", false).expect("rules");
    let pins = run_pins(&rules);
    let trees = mounted_trees(&rules);
    assert!(!trees.iter().any(|(path, _)| *path == tree), "{trees:?}");
    fs::remove_dir_all(&fake).expect("remove");
    fs::rename(&tree, main.join("elsewhere")).expect("move");
    assert_eq!(moved(&pins), Some(tree.as_path()));
}

/// A tree hidden whole gets no pin inside, and `bwrap` makes no mount on a tree git has removed.
#[test]
fn a_worktree_removed_between_two_commands_leaves_no_mount_and_no_pin() {
    let dir = Dir::new("unmounted");
    git_in(&dir.0, &["init", "-q", "main"]);
    let main = super::real(dir.0.join("main"));
    git_in(&main, &["commit", "-q", "--allow-empty", "-m", "base"]);
    // `gone/nested` makes `gone` a folder above a hidden one, which gets a `--bind`.
    for tree in ["gone", "gone/nested", "../outside"] {
        git_in(&main, &["worktree", "add", "-q", tree]);
    }
    let (gone, outside) = (main.join("gone"), dir.0.join("outside"));
    // Tracked on the worktree's branch, not in the index of the checkout.
    fs::write(gone.join(".env.example"), "x\n").expect("write");
    git_in(&gone, &["add", "-f", ".env.example"]);
    git_in(&gone, &["commit", "-q", "-m", "example"]);

    let mut rules = rules_of(&main, &main).expect("rules");
    // As a path of `VERIFY_ALLOWED_READS` in another worktree is reopened.
    rules.open.push(gone.join(".env.example"));
    let (pins, trees) = (run_pins(&rules), mounted_trees(&rules));
    let words = bwrap_args(&rules);
    let mounts = |words: &[String], tree: &Path| {
        let below = |word: &&String| Path::new(word).starts_with(tree);
        words.iter().filter(below).count()
    };
    assert!(mounts(&words, &gone) > 0 && mounts(&words, &outside) > 0);
    assert_eq!(unmounted(words.clone(), &trees), words);

    // Missing for another reason: git still records it, and the run stops.
    fs::rename(&gone, main.join("elsewhere")).expect("move");
    assert_eq!(unmounted(words.clone(), &trees), words);
    assert!(moved(&pins).is_some());
    fs::rename(main.join("elsewhere"), &gone).expect("move back");

    for tree in ["gone/nested", "gone", "../outside"] {
        git_in(&main, &["worktree", "remove", tree]);
    }
    assert_eq!(moved(&pins), None);
    // As `bwrap_args` builds them now that both are gone.
    assert_eq!(unmounted(words.clone(), &trees), bwrap_args(&rules));

    // Something at its path again is mounted over, and looked at.
    fs::create_dir(&gone).expect("make it again");
    assert!(mounts(&unmounted(words.clone(), &trees), &gone) > 0);
}

/// Nothing was there to move away from, so a step that writes the target stops no run.
#[test]
fn a_hidden_link_that_led_nowhere_has_not_moved() {
    let dir = Dir::new("dangling");
    dir.write("cfg/file");
    symlink(".env.local", dir.0.join("cfg/.env")).expect("link");
    let pins = pins(
        &Rules {
            closed: Vec::new(),
            open: Vec::new(),
            writable: vec![dir.0.clone()],
            locked: Vec::new(),
            hidden: vec![dir.0.join("cfg/.env")],
            net: None,
        },
        true,
    );
    dir.write("cfg/.env.local");
    assert_eq!(moved(&pins), None);
}

/// An earlier run in the main checkout left the link, which a worktree's run must not follow.
#[test]
fn a_link_left_in_the_main_checkout_reopens_nothing() {
    let dir = Dir::new("main-link");
    dir.write("other/tool");
    dir.write("main/tools/bin/tool");
    let main = dir.0.join("main");
    symlink(dir.0.join("other"), main.join("bin")).expect("link");
    let path = std::env::join_paths([main.join("bin"), main.join("tools/bin")]);
    let closed = [dir.0.clone()];
    let open = toolchain(&path.expect("join"), &closed, &[], &[main.clone()]);
    assert!(open.contains(&main.join("tools/bin")), "{open:?}");
    assert!(!open.contains(&dir.0.join("other")), "{open:?}");
}

fn rules_of(checkout: &Path, main: &Path) -> Result<Rules, String> {
    rules(checkout, &[], Some(main), true, &[], "", "", false)
}

#[test]
fn the_rules_follow_no_link_of_the_main_checkout() {
    let dir = Dir::new("main-read");
    dir.write("main/secret/key");
    dir.write("out/file");
    let main = dir.0.join("main");
    symlink("secret", main.join("notes")).expect("link");
    git_in(&dir.0, &["init", "-q", "out"]);
    let reads = main.join("notes").display().to_string();
    let out = dir.0.join("out");
    let rules = rules(&out, &[], Some(&main), false, &[], &reads, "", false).expect("rules");
    let secret = main.join("secret");
    assert!(!rules.open.contains(&secret), "{:?}", rules.open);

    // Nor through a link of the checkout under test, for a read relative to it.
    symlink("../main/secret", out.join("notes")).expect("link");
    let rules =
        super::rules(&out, &[], Some(&main), false, &[], "notes", "", false).expect("rules");
    assert!(!rules.open.contains(&secret), "{:?}", rules.open);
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
    let open = toolchain(&path.expect("join"), &closed, &[dir.0.join("co")], &[]);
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
        net: None,
    };
    let pins = pins(&rules, true);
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

#[test]
fn the_walk_skips_packages_everywhere_and_git_folders_at_the_top_only() {
    let dir = Dir::new("skips");
    git_in(&dir.0, &["init", "-q"]);
    let skipped = [
        "node_modules/.env",
        "a/node_modules/.env",
        "target/.env",
        "a/target/.env",
        ".git/.env",
        ".worktrees/x/.env",
    ];
    let walked = ["a/.git/.env", "a/.worktrees/x/.env"];
    for name in skipped.iter().chain(&walked) {
        dir.write(name);
    }
    let hidden = live_secrets(&dir.0, "", &[]).expect("list the secrets");
    for name in skipped {
        assert!(!hidden.contains(&dir.0.join(name)), "{name}: {hidden:?}");
    }
    for name in walked {
        assert!(hidden.contains(&dir.0.join(name)), "{name}: {hidden:?}");
    }
}

#[test]
fn a_worktree_kept_elsewhere_is_closed_and_one_inside_hidden() {
    let dir = Dir::new("elsewhere");
    let main = dir.0.join("main");
    git_in(&dir.0, &["init", "-q", "main"]);
    git_in(&main, &["commit", "-q", "--allow-empty", "-m", "base"]);
    git_in(&main, &["worktree", "add", "-q", "../out"]);
    git_in(&main, &["worktree", "add", "-q", "inner"]);
    // A worker writes `.git`, so an entry may name a folder that holds the checkout.
    let planted = main.join(".git/worktrees/planted/gitdir");
    dir.write("main/.git/worktrees/planted/gitdir");
    fs::write(planted, format!("{}/.git\n", dir.0.display())).expect("plant an entry");
    // Even pointing back: the folder holds the checkout.
    let admin = main.join(".git/worktrees/planted");
    fs::write(dir.0.join(".git"), format!("gitdir: {}\n", admin.display())).expect("point back");
    git_in(&main, &["worktree", "add", "-q", ".worktrees/y"]);

    // Nor does an entry naming a folder that does not point back make it a worktree.
    let forged = main.join(".git/worktrees/forged/gitdir");
    dir.write("main/.git/worktrees/forged/gitdir");
    dir.write("main/tests/file");
    fs::write(forged, format!("{}/tests/.git\n", main.display())).expect("forge an entry");
    // A link in the worktree kept elsewhere, and reads relative to the checkout.
    dir.write("out/secret/key");
    dir.write("main/plain");
    dir.write("main/secret/key");
    symlink("secret", dir.0.join("out/notes")).expect("link");
    symlink("secret", main.join("notes")).expect("link");
    let reads = format!("plain notes {}", dir.0.join("out/notes").display());

    let rules = rules(&main, &[], Some(&main), true, &[], &reads, "", false).expect("rules");
    let (out, inner) = (dir.0.join("out"), main.join("inner"));
    assert!(rules.closed.contains(&out), "{:?}", rules.closed);
    assert!(rules.hidden.contains(&inner), "{:?}", rules.hidden);
    // `.worktrees` is hidden whole.
    let kept = main.join(".worktrees/y");
    assert!(!rules.hidden.contains(&kept), "{:?}", rules.hidden);
    assert!(!rules.closed.contains(&dir.0), "{:?}", rules.closed);
    assert!(
        !rules.hidden.contains(&main.join("tests")),
        "{:?}",
        rules.hidden
    );
    assert!(rules.open.contains(&main.join("plain")), "{:?}", rules.open);
    for secret in [main.join("secret"), out.join("secret")] {
        assert!(!rules.open.contains(&secret), "{:?}", rules.open);
    }

    // `verify <commit id>` checks out a tree of its own: only `main` leads to the worktrees.
    git_in(&dir.0, &["init", "-q", "tree"]);
    let tree = super::real(dir.0.join("tree"));
    let rules = super::rules(&tree, &[], Some(&main), false, &[], "", "", false).expect("rules");
    assert!(rules.closed.contains(&out), "{:?}", rules.closed);

    // With no main checkout named, one inside it is closed like any other.
    let rules = super::rules(&out, &[], None, false, &[], "", "", false).expect("rules");
    assert!(rules.closed.contains(&inner), "{:?}", rules.closed);
}
