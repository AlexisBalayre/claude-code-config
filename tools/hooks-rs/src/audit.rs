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
        r"(^|[^A-Za-z0-9_]|\\[nrt]|%[0-9A-Fa-f]{2})((gh[pousr]_|github_pat_|xox[abeprs]-|xapp-|glpat-)[A-Za-z0-9_-]{10,}|[sr]k_live_[A-Za-z0-9]{10,}|(AKIA|ASIA)[A-Z0-9]{16}|AIza[A-Za-z0-9_-]{35}|npm_[A-Za-z0-9]{36}|sk-[A-Za-z0-9_-]{10,})|-----BEGIN [A-Z ]*PRIVATE KEY",
    ),
    ("dash", "[\u{2014}\u{2013}]"),
];

/// Whether `text` holds an address, less three exact shapes that are not one: the
/// `noreply@anthropic.com` address ending a `Co-Authored-By:` trailer, a `git@<host>:` remote
/// and `<name>@<version>`, whose domain is digits and dots. No domain is exempt.
fn email_hit(regex: &Regex, text: &str) -> bool {
    let body = text
        .trim_end()
        .strip_suffix("<noreply@anthropic.com>")
        .filter(|rest| {
            rest.trim_start()
                .to_ascii_lowercase()
                .starts_with("co-authored-by:")
        })
        .unwrap_or(text);
    regex.find_iter(body).any(|found| {
        let address = found.as_str();
        let domain = address.split_once('@').map_or("", |(_, domain)| domain);
        let version = domain.chars().all(|c| c.is_ascii_digit() || c == '.');
        let remote = address.starts_with("git@") && body[found.end()..].starts_with(':');
        !version && !remote
    })
}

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
            let hit = if kind.as_str() == "email" {
                email_hit(regex, text)
            } else {
                regex.is_match(text)
            };
            if hit {
                self.hits.insert(format!("{kind} {place}"));
            }
        }
    }

    /// The names of the files a diff changes, from `git diff --name-only -z` in the order of the
    /// patch. A name is a place `filename:<n>` for the nth file, never the name, which may be
    /// what the rule matched. Git's own list holds the names the patch headers leave out (an
    /// added empty file, a binary one).
    pub fn names(&mut self, list: &str) {
        for (at, name) in list.split('\0').filter(|name| !name.is_empty()).enumerate() {
            self.line(&format!("filename:{}", at + 1), name);
        }
    }

    /// Each added line of a `git diff -U0 --no-prefix` listing, by `<file>:<line>`. A binary
    /// file has no line to read: it is a hit of its own, at `filename:<n>` as `names` numbers it.
    pub fn diff(&mut self, diff: &str) {
        let (mut file, mut at, mut header, mut count) = (String::new(), 0u64, false, 0);
        for line in diff.split('\n') {
            if line.starts_with("diff --git ") {
                header = true;
                count += 1;
            } else if header && line.starts_with("Binary files ") {
                self.hits.insert(format!("binary filename:{count}"));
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
    fn reads_the_token_shapes_of_the_common_services() {
        let upper = "ABCDEFGHIJKLMNOP";
        let mixed = "abcDEF0123".repeat(4);
        for key in [
            format!("ghp_{mixed}"),
            format!("gho_{mixed}"),
            format!("ghs_{mixed}"),
            format!("ghu_{mixed}"),
            format!("ghr_{mixed}"),
            format!("github_pat_{mixed}"),
            format!("xoxb-{mixed}"),
            format!("xoxe-{mixed}"),
            format!("xapp-{mixed}"),
            format!("AKIA{upper}"),
            format!("ASIA{upper}"),
            format!("glpat-{mixed}"),
            format!("AIza{}", &mixed[..35]),
            format!("npm_{}", &mixed[..36]),
            format!("sk-{mixed}"),
            format!("sk_live_{mixed}"),
            format!("rk_live_{mixed}"),
        ] {
            for text in [
                format!("key {key}"),
                format!("KEY={key}"),
                key.clone(),
                // After an escape that ends in a letter, or a percent-encoding.
                format!("a\\n{key}"),
                format!("a%3D{key}"),
                format!("a%20{key}"),
            ] {
                let mut audit = Audit::new(&[]);
                audit.text("m", &text);
                assert_eq!(audit.verdict("h"), ["AUDIT hit token m:1"], "{text}");
            }
        }
    }

    #[test]
    fn reads_no_token_in_an_identifier_or_a_bare_prefix() {
        for text in [
            "ASIA and npm_ and AIza and glpat- alone",
            r#"("npm_config_userconfig", &[""]),"#,
            "npm_package_version npm_config_registry npm_lifecycle_event",
            "ASIA_PACIFIC_REGION",
            "network_live_statistics task_live_updates_enabled",
            "my_ghp_abcdefghijklmnop",
            "AKIA_ABCDEFGHIJKLMNOP",
            // One character short of each fixed tail.
            "AKIAABCDEFGHIJKLMNO",
            "ASIAABCDEFGHIJKLMNO",
            "AIzaabcDEF0123abcDEF0123abcDEF0123abcD",
            "npm_abcDEF0123abcDEF0123abcDEF0123abcDE",
        ] {
            let mut audit = Audit::new(&[]);
            audit.text("m", text);
            assert_eq!(audit.verdict("h"), ["AUDIT ok h"], "{text}");
        }
    }

    #[test]
    fn exempts_only_the_exact_shapes_that_are_no_address() {
        let mut audit = Audit::new(&[]);
        audit.text(
            "m",
            "Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>\n\
             url = git@github.com:o/r.git\n\
             npx @anthropic-ai/claude-code@2.1.332\n\
             task-management and risk-assessment-plan",
        );
        assert_eq!(audit.verdict("h"), ["AUDIT ok h"]);
        for real in [
            "mail a@b.example",
            "git@example.com",
            "Co-Authored-By: A <a@anthropic.com>",
            "Co-Authored-By: A <a@b.example> <noreply@anthropic.com>",
            "noreply@anthropic.com",
        ] {
            let mut audit = Audit::new(&[]);
            audit.text("m", real);
            assert_eq!(audit.verdict("h"), ["AUDIT hit email m:1"], "{real}");
        }
    }

    #[test]
    fn reads_the_names_and_binaries_of_a_diff() {
        let mut audit = Audit::new(&["Acme".to_owned()]);
        audit.diff(
            "diff --git x x\nBinary files /dev/null and x differ\n\
             diff --git y z\nsimilarity index 90%\nrename from y\nrename to acme/z\n\
             diff --git d d\ndeleted file mode 100644\n--- d\n+++ /dev/null\n",
        );
        audit.names("x\0acme/z\0d\0");
        assert_eq!(
            audit.verdict("h"),
            [
                "AUDIT hit binary filename:1",
                "AUDIT hit term Acme filename:2"
            ]
        );

        // An added empty file has no `+++` header: its name comes from the list alone.
        let mut audit = Audit::new(&["Acme".to_owned()]);
        audit.diff(
            "diff --git acme/.keep acme/.keep\nnew file mode 100644\nindex 0000000..e69de29\n",
        );
        audit.names("acme/.keep\0");
        assert_eq!(audit.verdict("h"), ["AUDIT hit term Acme filename:1"]);
    }

    #[test]
    fn a_term_is_a_whole_word_in_any_case() {
        let mut audit = Audit::new(&["Acme".to_owned()]);
        audit.text("m", "acmeish and ACME-corp\nacmes");
        assert_eq!(audit.verdict("h"), ["AUDIT hit term Acme m:1"]);
    }
}
