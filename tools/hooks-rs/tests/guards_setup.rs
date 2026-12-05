mod common;
use common::{git, TempDir};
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

/// A git project, a fake plugin (a PIN beside a copy of the script) and a file:// release holding
/// `payload` as the asset of tag v9.9.9, when given.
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
        if let Some(payload) = payload {
            std::fs::create_dir_all(root.join("release/v9.9.9")).unwrap();
            std::fs::write(root.join(format!("release/v9.9.9/{}", asset())), payload).unwrap();
        }
        World { dir }
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn setup(&self) -> Output {
        Command::new("sh")
            .arg(self.dir.path().join("plugin/scripts/claude-hooks-setup"))
            .current_dir(self.project())
            .env(
                "HOOKS_RELEASE_URL",
                format!("file://{}", self.dir.path().join("release").display()),
            )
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
    for hook in ["pre-commit", "pre-push"] {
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
fn the_git_hooks_go_where_core_hooks_path_points() {
    let world = World::new("setup-hooks-path", Some("x\n"));
    git(&world.project(), &["config", "core.hooksPath", ".husky/_"]);
    let out = world.setup();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(world.read(".husky/_/pre-commit").is_some());
    assert!(world.read(".git/hooks/pre-commit").is_none());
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
