use crate::added_lines::git_loud;
use crate::common::git;
use regex_lite::Regex;
use std::process::exit;

const RELEASE_TAGS: &str = "v[0-9]*.[0-9]*.[0-9]*";
/// What the released binary is built from: a commit that touches none of it ships nothing new.
const BINARY_PATHS: [&str; 2] = [
    ":(top)tools/hooks-rs",
    ":(top).github/workflows/release.yml",
];

/// Print the next release tag for HEAD, or nothing when no commit since the last release
/// warrants one: only commits that touch the binary's sources count.
pub fn run() {
    match next() {
        Ok(Some(tag)) => println!("{tag}"),
        Ok(None) => {}
        Err(code) => exit(code),
    }
}

fn next() -> Result<Option<String>, i32> {
    // A re-run of an old workflow run sits on a commit a later release already shipped.
    let released = ["tag", "--contains", "HEAD", "--list", RELEASE_TAGS];
    if git(".", &released).is_some_and(|tags| !tags.is_empty()) {
        return Ok(None);
    }
    let describe = ["describe", "--tags", "--abbrev=0", "--match", RELEASE_TAGS];
    let last = git(".", &describe);
    let (major, minor, patch) = match &last {
        None => (0, 0, 0),
        Some(tag) => parse(tag).ok_or_else(|| {
            eprintln!("ERROR: the last release tag '{tag}' is not vX.Y.Z.");
            1
        })?,
    };
    let range = last.map_or_else(|| "HEAD".to_owned(), |tag| format!("{tag}..HEAD"));
    // %x1e ends each subject so a body line shaped like a subject cannot bump the version.
    let log = git_loud(
        &[
            &["log", "--format=%s%x1e%n%b", &range, "--"][..],
            &BINARY_PATHS,
        ]
        .concat(),
    )?;

    let pattern = |pattern| Regex::new(pattern).expect("a valid pattern");
    let bang = pattern(r"^[a-z]+(\([^)]*\))?!:");
    let feat = pattern(r"^feat(\([^)]*\))?:");
    let fix = pattern(r"^(fix|perf)(\([^)]*\))?:");
    let footer = pattern(r"^BREAKING[ -]CHANGE:");
    let level = |line: &str| match line.contains('\x1e') {
        true if bang.is_match(line) => 3,
        true if feat.is_match(line) => 2,
        true if fix.is_match(line) => 1,
        false if footer.is_match(line) => 3,
        _ => 0,
    };
    Ok(match log.lines().map(level).max() {
        Some(3) => Some(format!("v{}.0.0", major + 1)),
        Some(2) => Some(format!("v{major}.{}.0", minor + 1)),
        Some(1) => Some(format!("v{major}.{minor}.{}", patch + 1)),
        _ => None,
    })
}

/// The version a `vX.Y.Z` tag names.
pub(crate) fn parse(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v')?.split('.').map(|part| {
        part.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| part.parse().ok())?
    });
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}
