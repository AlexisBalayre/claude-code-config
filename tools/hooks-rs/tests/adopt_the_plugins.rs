use std::path::Path;

const MARKER: &str = "<!-- drift: ";

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path))
        .unwrap_or_else(|error| panic!("read {path}: {error}"))
}

fn trimmed(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

/// Each marker comment names a file; the fenced block after it must be a run of that file's lines.
fn blocks(guide: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut lines = guide.lines();
    while let Some(line) = lines.next() {
        let Some(rest) = line.strip_prefix(MARKER) else {
            continue;
        };
        let file = rest.trim_end_matches("-->").trim().to_string();
        let fence = lines.next().expect("a fence after the marker");
        assert!(
            fence.starts_with("```"),
            "{file}: no fence after the marker"
        );
        let body: Vec<&str> = lines
            .by_ref()
            .take_while(|l| !l.starts_with("```"))
            .collect();
        found.push((file, body.join("\n")));
    }
    found
}

#[test]
fn every_marked_block_is_a_run_of_its_file() {
    let guide = read("docs/how-to/adopt-the-plugins.md");
    let found = blocks(&guide);
    assert_eq!(found.len(), 3, "the guide marks three blocks");
    for (file, block) in found {
        let source = read(&file);
        let want = trimmed(&block);
        let have = trimmed(&source);
        assert!(
            !want.is_empty() && have.windows(want.len()).any(|run| run == want.as_slice()),
            "a block of the guide is no longer a run of {file}:\n{block}"
        );
    }
}
