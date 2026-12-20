// `build.rs` includes this file, so it holds no `use` and no inner doc comment.

/// Where this repository's plugins may be: plugins/, else vendor/, where `template-sync` puts a
/// plugin file in a project made from the template unless its `HOME` keeps that file's path.
pub const PLUGINS: [&str; 2] = ["plugins", "vendor/claude-code-config/plugins"];

/// The plugin folder `dir` under `root` that holds `file`, in the first of [`PLUGINS`] that has it.
pub fn plugin_dir(root: &std::path::Path, dir: &str, file: &str) -> Option<std::path::PathBuf> {
    PLUGINS
        .map(|plugins| root.join(plugins).join(dir))
        .into_iter()
        .find(|found| found.join(file).is_file())
}
