use crate::common::project_dir;
use std::path::Path;

/// Exit 1 with a warning when this binary was not built from the checkout's tools/hooks-rs.
pub fn run() {
    let dir = Path::new(&project_dir()).join("tools/hooks-rs");
    // A project that copied the binary without the crate has nothing to compare against.
    if !dir.is_dir()
        || crate::stamp::stamp(&dir).is_ok_and(|stamp| stamp == env!("CLAUDE_HOOKS_STAMP"))
    {
        return;
    }
    eprintln!(
        "claude-hooks: this binary was built from other sources than tools/hooks-rs, so its guards may lag this checkout: run `bash scripts/setup.sh`."
    );
    std::process::exit(1)
}
