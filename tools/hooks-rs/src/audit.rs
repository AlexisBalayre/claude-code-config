//! The lead's audit of a head: the leak and dash checks of the lead skill's §5 over the added
//! lines, the commit messages and the PR text, as one verdict. A hit names its kind and where it
//! sits, never the text it matched, which may be a secret.

use regex_lite::Regex;
use std::collections::BTreeSet;

/// Regexes of what no public repository should hold, by the kind a hit prints.
const LEAKS: [(&str, &str); 4] = [
    ("path", r"/(Users|home)/[A-Za-z0-9._-]+"),
    ("email", r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z0-9.-]+"),
    (
        "token",
        r"(ghp_|gho_|ghs_|github_pat_|sk-|xox[abprs]-|AKIA)[A-Za-z0-9_-]{10,}|-----BEGIN [A-Z ]*PRIVATE KEY",
    ),
    ("dash", "[\u{2014}\u{2013}]"),
];

/// The text to read, and what to read it for.
pub struct Audit {
    rules: Vec<(String, Regex)>,
    hits: BTreeSet<String>,
}

impl Audit {
    /// `terms` are names checked as whole words, case-insensitive.
    pub fn new(terms: &[String]) -> Audit {
        let mut rules: Vec<(String, Regex)> = LEAKS
            .iter()
            .filter_map(|(kind, pattern)| Some((kind.to_string(), Regex::new(pattern).ok()?)))
            .collect();
        for term in terms {
            let pattern = format!(
                r"(?i)(^|[^A-Za-z0-9_]){}($|[^A-Za-z0-9_])",
                regex_lite::escape(term)
            );
            if let Ok(regex) = Regex::new(&pattern) {
                rules.push((format!("term {term}"), regex));
            }
        }
        Audit {
            rules,
            hits: BTreeSet::new(),
        }
    }

    fn line(&mut self, place: &str, text: &str) {
        for (kind, regex) in &self.rules {
            if regex.is_match(text) {
                self.hits.insert(format!("{kind} {place}"));
            }
        }
    }

    /// Each added line of a `git diff -U0 --no-prefix` listing.
    pub fn diff(&mut self, diff: &str) {
        let (mut file, mut at, mut header) = (String::new(), 0u64, false);
        for line in diff.split('\n') {
            if line.starts_with("diff --git ") {
                header = true;
            } else if header && line.starts_with("+++ ") {
                file = line[4..].to_owned();
                header = false;
            } else if let Some(hunk) = line.strip_prefix("@@ ") {
                // `-a,b +c,d @@`: the added side starts at c.
                at = hunk
                    .split(" +")
                    .nth(1)
                    .and_then(|new| new.split([',', ' ']).next())
                    .and_then(|start| start.parse().ok())
                    .unwrap_or(0);
            } else if line.starts_with('+') && !header {
                self.line(&format!("{file}:{at}"), &line[1..]);
                at += 1;
            }
        }
    }

    /// A commit message, or the PR text, named by `place`.
    pub fn text(&mut self, place: &str, text: &str) {
        for (number, line) in text.lines().enumerate() {
            self.line(&format!("{place}:{}", number + 1), line);
        }
    }

    /// The verdict lines: one `AUDIT ok <head>`, or each hit.
    pub fn verdict(&self, head: &str) -> Vec<String> {
        if self.hits.is_empty() {
            return vec![format!("AUDIT ok {head}")];
        }
        self.hits
            .iter()
            .map(|hit| format!("AUDIT hit {hit}"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Audit;

    const DIFF: &str =
        "diff --git a/f b/f\n--- f\n+++ f\n@@ -1,0 +5,2 @@\n+clean\n+see /Users/someone/x\n";

    #[test]
    fn a_clean_diff_is_ok() {
        let mut audit = Audit::new(&[]);
        audit.diff("diff --git a/f b/f\n--- f\n+++ f\n@@ -1 +1 @@\n+fine\n");
        assert_eq!(audit.verdict("abc"), ["AUDIT ok abc"]);
    }

    #[test]
    fn a_hit_names_its_kind_and_line_but_not_the_text() {
        let mut audit = Audit::new(&[]);
        audit.diff(DIFF);
        assert_eq!(audit.verdict("abc"), ["AUDIT hit path f:6"]);
    }

    #[test]
    fn reads_emails_tokens_dashes_and_the_pr_text() {
        let mut audit = Audit::new(&[]);
        audit.text(
            "commit 1234567",
            "a@b.example\nghp_abcdefghijkl\nx \u{2014} y",
        );
        audit.text("pr.md", "-----BEGIN RSA PRIVATE KEY-----");
        assert_eq!(
            audit.verdict("abc"),
            [
                "AUDIT hit dash commit 1234567:3",
                "AUDIT hit email commit 1234567:1",
                "AUDIT hit token commit 1234567:2",
                "AUDIT hit token pr.md:1",
            ]
        );
    }

    #[test]
    fn a_term_is_a_whole_word_in_any_case() {
        let mut audit = Audit::new(&["Acme".to_owned()]);
        audit.text("m", "acmeish and ACME-corp\nacmes");
        assert_eq!(audit.verdict("h"), ["AUDIT hit term Acme m:1"]);
    }
}
