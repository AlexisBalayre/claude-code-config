use crate::common::Config;
use std::path::Path;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Gate,
    Stop,
    Install,
}

type Cloner = fn(&Path, &Path) -> std::io::Result<()>;

fn sync(_top: &Path, _config: &Config, _mode: Mode, _cloner: Cloner) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let done = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status();
        assert!(done.is_ok_and(|status| status.success()), "git {args:?}");
    }

    // The real clone succeeds on APFS, so only an injected failure reaches this path on a Mac.
    #[test]
    fn a_filesystem_without_copy_on_write_installs() {
        let root = std::env::temp_dir().join(format!("claude-hooks-{}-no-cow", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let main = root.join("main");
        std::fs::create_dir_all(main.join(".claude")).expect("the fixture");
        git(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join(".gitignore"), "node_modules/\n.worktrees/\n").expect("ignore");
        std::fs::write(main.join("lock"), "v1\n").expect("lock");
        std::fs::write(
            main.join(".claude/project.env"),
            "DEPS_LOCKFILES=lock\nDEPS_DIRS=node_modules\nINSTALL_CMD='mkdir -p node_modules && echo installed >node_modules/pkg'\n",
        )
        .expect("profile");
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "init"]);
        std::fs::create_dir(main.join("node_modules")).expect("main's folder");
        std::fs::write(main.join("node_modules/pkg"), "main\n").expect("main's package");
        git(
            &main,
            &["worktree", "add", "-q", "-b", "feature/x", ".worktrees/x"],
        );
        let wt = main
            .join(".worktrees/x")
            .canonicalize()
            .expect("the worktree");

        let unsupported: Cloner = |_, _| Err(std::io::Error::from_raw_os_error(libc::ENOTSUP));
        let done = sync(&wt, &Config::load(&wt), Mode::Gate, unsupported);
        let installed = std::fs::read_to_string(wt.join("node_modules/pkg")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(done, Ok(()));
        assert_eq!(installed, "installed\n");
    }
}
