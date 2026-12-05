// build.rs pulls this file in with include!, so it names everything by its full path.

/// The worker templates the binary embeds, as paths under the repository root.
pub const WORKER_TEMPLATES: [&str; 3] = [
    ".claude/worker/worker-prompt.md",
    ".claude/worker/worker-settings.json",
    ".claude/worker/workers.tmux.conf",
];

/// Hash the crate's compile inputs under `dir`: its manifests, build script, `src/**/*.rs` and the
/// worker templates two directories up, which `worker_launch` includes as text.
pub fn stamp(dir: &std::path::Path) -> std::io::Result<String> {
    use sha2::Digest;
    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                rust_files(&path, out)?;
            } else if path.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut files: Vec<_> = [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "build.rs",
    ]
    .iter()
    .map(|name| dir.join(name))
    .collect();
    rust_files(&dir.join("src"), &mut files)?;
    files.extend(
        WORKER_TEMPLATES
            .iter()
            .map(|name| dir.join("../..").join(name)),
    );
    files.sort();
    let mut hash = sha2::Sha256::new();
    for file in files {
        // A project that copied the crate without its templates hashes them as missing.
        let bytes = std::fs::read(&file).or_else(|error| match error.kind() {
            std::io::ErrorKind::NotFound => Ok(Vec::new()),
            _ => Err(error),
        })?;
        let name = file.strip_prefix(dir).unwrap_or(&file);
        // The length keeps one file's end from reading as the next file's start.
        hash.update(name.to_string_lossy().as_bytes());
        hash.update([0]);
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    Ok(format!("{:x}", hash.finalize()))
}
