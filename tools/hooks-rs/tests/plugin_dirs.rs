mod common;

use common::{write, TempDir};

include!("../src/plugin_dirs.rs");

#[test]
fn a_checkouts_own_plugins_win_over_the_vendored_ones() {
    let tmp = TempDir::new("plugin-dirs");
    let found = || plugin_dir(tmp.path(), "guards/worker", "worker-prompt.md");
    assert_eq!(found(), None);
    for plugins in ["vendor/claude-code-config/plugins", "plugins"] {
        let dir = tmp.path().join(plugins).join("guards/worker");
        write(&dir.join("worker-prompt.md"), "text\n");
        assert_eq!(found(), Some(dir));
    }
}
