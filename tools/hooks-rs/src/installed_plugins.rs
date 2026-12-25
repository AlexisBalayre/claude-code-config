// The plugins a project's settings enable, and the folders Claude Code installed them to.
// `tests/installed_plugins.rs` includes this file, so it holds no `use crate::` or inner doc.

use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;

/// The ids, `name@marketplace`, that `settings` enables for the plugin `name`.
pub fn enabled(settings: &str, name: &str) -> Vec<String> {
    let settings: Value = serde_json::from_str(settings).unwrap_or_default();
    let set = settings["enabledPlugins"].as_object();
    set.into_iter()
        .flatten()
        .filter(|(id, on)| **on == true && id.split_once('@').is_some_and(|(of, _)| of == name))
        .map(|(id, _)| id.clone())
        .collect()
}

/// The rows of `claude plugin list --json`, run in `main`, waiting at most `limit`.
pub fn installed(claude: &str, main: &Path, limit: Duration) -> Result<Vec<Value>, String> {
    let failed = |why: String| format!("claude plugin list: {why}");
    let mut child = Command::new(claude)
        .args(["plugin", "list", "--json"])
        .current_dir(main)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| failed(error.to_string()))?;
    let mut stdout = child.stdout.take().expect("a piped stdout");
    let (send, receive) = channel();
    // Read as it writes: a long list would fill the pipe and never exit.
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = send.send(stdout.read_to_end(&mut text).map(|_| text));
    });
    let text = receive.recv_timeout(limit);
    if text.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|error| failed(error.to_string()))?;
    let text = text
        .map_err(|_| failed(format!("no answer in {}s", limit.as_secs())))?
        .map_err(|error| failed(error.to_string()))?;
    if !status.success() {
        return Err(failed(status.to_string()));
    }
    serde_json::from_slice(&text).map_err(|error| failed(error.to_string()))
}

/// The folder of the enabled plugin `id` among `rows`: the install for the project at `main`,
/// else the user's. A project's row names its main checkout, never a worktree.
pub fn install_path(rows: &[Value], main: &Path, id: &str) -> Option<PathBuf> {
    let main = main.canonicalize().ok()?;
    let here = |row: &&Value| {
        let project = row["projectPath"].as_str();
        project.and_then(|path| Path::new(path).canonicalize().ok()) == Some(main.clone())
    };
    let wanted = || {
        rows.iter()
            .filter(|row| row["id"] == id && row["enabled"] == true)
    };
    let row = wanted()
        .find(here)
        .or_else(|| wanted().find(|row| row["scope"] == "user"))?;
    let folder = PathBuf::from(row["installPath"].as_str()?);
    folder
        .join(".claude-plugin/plugin.json")
        .is_file()
        .then_some(folder)
}
