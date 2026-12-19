include!("src/stamp.rs");

fn main() {
    for input in [
        "src",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "build.rs",
    ] {
        println!("cargo:rerun-if-changed={input}");
    }
    let dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets the manifest dir");
    let stamp = stamp(std::path::Path::new(&dir)).expect("hash the crate sources");
    println!("cargo:rustc-env=CLAUDE_HOOKS_STAMP={stamp}");

    // The worker templates sit in the guards plugin, which `template-sync` puts under vendor/ in a
    // project made from the template.
    let worker = ["plugins", "vendor/claude-code-config/plugins"]
        .map(|plugins| {
            std::path::Path::new(&dir)
                .join("../..")
                .join(plugins)
                .join("guards/worker")
        })
        .into_iter()
        .find(|worker| worker.is_dir())
        .expect("the worker templates in plugins/guards/worker");
    println!("cargo:rerun-if-changed={}", worker.display());
    println!("cargo:rustc-env=WORKER_TEMPLATES={}", worker.display());
}
