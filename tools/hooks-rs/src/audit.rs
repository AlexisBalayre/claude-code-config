//! The lead's audit of a head: the leak and dash checks of the lead skill's §5 over the added
//! lines, the commit messages and the PR text, as one verdict. A hit names its kind and where it
//! sits, never the text it matched, which may be a secret.

use regex_lite::Regex;
use std::collections::{BTreeSet, HashMap};

/// Regexes of what no public repository should hold, by the kind a hit prints.
const LEAKS: [(&str, &str); 4] = [
    ("path", r"/(Users|home)/[A-Za-z0-9._-]+"),
    ("email", r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z0-9.-]+"),
    (
        "token",
        r"gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{82}|(AKIA|ASIA)[A-Z0-9]{16}|AIza[A-Za-z0-9_-]{35}|npm_[A-Za-z0-9]{36}|glpat-[A-Za-z0-9_-]{20}|[sr]k_live_[A-Za-z0-9]{24,}|(^|[^A-Za-z0-9]|\\[nrt]|\\x[0-9A-Fa-f]{2}|\\u[0-9A-Fa-f]{4}|%[0-9A-Fa-f]{2})(sk-[A-Za-z0-9_-]{10,}|(xox[abeprs]|xapp)-[A-Za-z0-9-]{20,})|-----BEGIN [A-Z ]*PRIVATE KEY",
    ),
    ("dash", "[\u{2014}\u{2013}]"),
];

/// Whether `text` holds an address, less three exact shapes that are not one: the
/// `noreply@anthropic.com` address ending a `Co-Authored-By:` trailer, a `git@<host>:` remote
/// and `<name>@<version>`, whose domain is digits and dots after an optional `v`. No domain is
/// exempt.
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
        let version = domain
            .strip_prefix('v')
            .unwrap_or(domain)
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.');
        let remote = address.starts_with("git@") && body[found.end()..].starts_with(':');
        !version && !remote
    })
}

/// The first kind of leak `text` holds, a dash aside: `token`, `path` or `email`.
pub fn leak_kind(text: &str) -> Option<&'static str> {
    let mut audit = Audit::labelled(&[], false);
    audit.text("", text);
    ["token", "path", "email"].into_iter().find(|kind| {
        if *kind == "path" {
            home_path(text)
        } else {
            audit.hits.iter().any(|hit| hit.starts_with(kind))
        }
    })
}

/// The path rule for a comment, where one inside a relative path, as in `src/home/x`, is a
/// repository's own folder.
fn home_path(text: &str) -> bool {
    let regex = Regex::new(LEAKS[0].1).expect("the path rule");
    let found = regex
        .find_iter(text)
        .any(|found| !in_relative_path(&text[..found.start()]));
    found
}

/// Whether the path characters that end `before` read as a relative path or a web address. What
/// is unclear does not.
fn in_relative_path(before: &str) -> bool {
    let head = before.trim_end_matches(|c: char| c.is_alphanumeric() || "._-/@()[]~+".contains(c));
    let mut run = &before[head.len()..];
    // `](/x` and `f(/x` open a path of their own.
    if let Some(at) = run.rfind("(/") {
        run = &run[at + 1..];
    }
    if run.starts_with("//") && (head.ends_with("http:") || head.ends_with("https:")) {
        return true;
    }
    // After these the run is the tail of an escape or of a longer folder name, as `R&D`.
    if head.ends_with(|c: char| "\\&,;?%".contains(c) || c.is_control() && !c.is_whitespace()) {
        return false;
    }
    let run = run.trim_start_matches('(');
    // `./` is relative; `@/` is an import alias, `=@/` names a file.
    run == "."
        || run == "@" && !head.ends_with('=')
        // A `[` never closed is a colour or erase code, as `[35m[K`, or unclear.
        || run.rfind('[') <= run.rfind(']')
            && !run.starts_with(['-', '/'])
            && !run.ends_with('(')
            // The end of a colour code written with colons, as `38:5:196m`.
            && !(head.ends_with(':') && run.ends_with('m'))
            && run.contains(|c: char| c.is_ascii_alphanumeric())
}

/// The text to read, and what to read it for.
pub struct Audit {
    rules: Vec<(String, Regex)>,
    hits: BTreeSet<String>,
}

impl Audit {
    /// `terms` are names checked as whole words, case-insensitive.
    #[cfg(test)]
    pub fn new(terms: &[String]) -> Audit {
        Audit::labelled(terms, false)
    }

    /// As `new`; with `hide`, a term hit names the term by its place in `terms` (`term #2`),
    /// never by the name.
    pub fn labelled(terms: &[String], hide: bool) -> Audit {
        let mut rules: Vec<(String, Regex)> = LEAKS
            .iter()
            .filter_map(|(kind, pattern)| Some((kind.to_string(), Regex::new(pattern).ok()?)))
            .collect();
        for (at, term) in terms.iter().enumerate() {
            let pattern = format!(
                r"(?i)(^|[^A-Za-z0-9_]){}($|[^A-Za-z0-9_])",
                regex_lite::escape(term)
            );
            if let Ok(regex) = Regex::new(&pattern) {
                let name = if hide {
                    format!("#{}", at + 1)
                } else {
                    term.clone()
                };
                rules.push((format!("term {name}"), regex));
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

    /// A diff, from its `--numstat -z --no-renames --submodule=short` listing and its `-U0
    /// --no-prefix` patch. The listing numbers the files: a place is `<prefix>filename:<n>` for
    /// the nth, or `<prefix>filename:<n>:<line>` for an added line, never the name, which may be
    /// what a rule matched. A binary file (`-` for its added count) has no line to read: it is a
    /// hit of its own. A patch section takes its number from its `+++` name, so a type change,
    /// which a patch splits in two, keeps one. A name git quotes has no number: its lines sit at
    /// `filename:0`.
    pub fn diff(&mut self, prefix: &str, numstat: &str, patch: &str) {
        let mut numbers = HashMap::new();
        for (at, entry) in numstat.split('\0').filter(|e| !e.is_empty()).enumerate() {
            let mut fields = entry.splitn(3, '\t');
            let (added, name) = (fields.next().unwrap_or(""), fields.nth(1).unwrap_or(""));
            let place = format!("{prefix}filename:{}", at + 1);
            if added == "-" {
                self.hits.insert(format!("binary {place}"));
            }
            self.line(&place, name);
            numbers.entry(name).or_insert(at + 1);
        }
        let (mut at, mut header, mut file) = (0u64, false, 0);
        for line in patch.split('\n') {
            if line.starts_with("diff --git ") {
                header = true;
            } else if let (true, Some(name)) = (header, line.strip_prefix("+++ ")) {
                // Git ends the header of a name with a space in it with a tab.
                file = numbers
                    .get(name.trim_end_matches('\t'))
                    .copied()
                    .unwrap_or(0);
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
                self.line(&format!("{prefix}filename:{file}:{at}"), &line[1..]);
                at += 1;
            }
        }
    }

    /// A raw commit object (`git cat-file commit`): the author and committer without their
    /// dates, unless it is `own`; any other header line, a signature's included, at
    /// `commit <id> header:<n>`; and the whole message, in which a NUL breaks a line.
    pub fn commit(&mut self, id: &str, raw: &str, own: &str) {
        let (head, body) = raw.split_once("\n\n").unwrap_or((raw, ""));
        // `remerge` shows no diff for an octopus merge: its content is unread, so it is a hit.
        if head
            .lines()
            .filter(|line| line.starts_with("parent "))
            .count()
            > 2
        {
            self.hits.insert(format!("octopus commit {id}"));
        }
        for (at, line) in head.lines().enumerate() {
            let who = line
                .strip_prefix("author ")
                .map(|who| ("author", who))
                .or_else(|| {
                    line.strip_prefix("committer ")
                        .map(|who| ("committer", who))
                });
            if let Some((role, who)) = who {
                // `name <email> <seconds> <zone>`
                let who = who.rsplitn(3, ' ').nth(2).unwrap_or(who);
                if who != own {
                    self.text(&format!("commit {id} {role}"), who);
                }
            } else {
                self.line(&format!("commit {id} header:{}", at + 1), line);
            }
        }
        self.text(&format!("commit {id}"), &body.replace('\0', "\n"));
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
        audit.diff(
            "",
            "1\t0\tf\0",
            "diff --git a/f b/f\n--- f\n+++ f\n@@ -1 +1 @@\n+fine\n",
        );
        assert_eq!(audit.verdict("abc"), ["AUDIT ok abc"]);
    }

    #[test]
    fn a_hit_names_its_kind_and_line_but_not_the_text() {
        let mut audit = Audit::new(&[]);
        audit.diff("", "2\t0\tf\0", DIFF);
        assert_eq!(audit.verdict("abc"), ["AUDIT hit path filename:1:6"]);
    }

    #[test]
    fn reads_emails_tokens_dashes_and_the_pr_text() {
        let mut audit = Audit::new(&[]);
        audit.text(
            "commit 1234567",
            "a@b.example\nghp_ABCDEFGHIJabcdefghij0123456789ABCDEF\nx \u{2014} y",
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
        let pool = "ABCDEF0123".repeat(9);
        // Each prefix with the shortest tail it reads.
        let shapes = "ghp_/36 gho_/36 ghs_/36 ghu_/36 ghr_/36 github_pat_/82 xoxb-/20 xoxe-/20 \
                      xapp-/20 AKIA/16 ASIA/16 glpat-/20 AIza/35 npm_/36 sk-/10 sk_live_/24 rk_live_/24";
        for shape in shapes.split(' ') {
            let (prefix, tail) = shape.split_once('/').expect("a shape");
            let tail: usize = tail.parse().expect("a length");
            let key = format!("{prefix}{}", &pool[..tail]);
            // After a space, an escape of either kind or an encoded `=`.
            for edge in ["", "key ", "a=", "a\\n", "a\\x3d", "a%3d"] {
                let mut audit = Audit::new(&[]);
                audit.text("m", &format!("{edge}{key}"));
                assert_eq!(audit.verdict("h"), ["AUDIT hit token m:1"], "{edge}{key}");
            }
            // One character short of the tail is no key.
            let mut audit = Audit::new(&[]);
            audit.text("m", &format!("key {prefix}{}", &pool[..tail - 1]));
            assert_eq!(audit.verdict("h"), ["AUDIT ok h"], "{prefix}");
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
            "flexapp-component-library-version-2-final",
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
        // `x` is binary, `acme/z` is the second file, and a deleted file has no added line.
        let mut audit = Audit::new(&["Acme".to_owned()]);
        audit.diff(
            "",
            "-\t-\tx\x000\t0\tacme/z\x000\t1\td\x00",
            "diff --git x x\nBinary files /dev/null and x differ\n\
             diff --git acme/z acme/z\n--- /dev/null\n+++ acme/z\n@@ -0,0 +1 @@\n+ok\n\
             diff --git d d\ndeleted file mode 100644\n--- d\n+++ /dev/null\n",
        );
        assert_eq!(
            audit.verdict("h"),
            [
                "AUDIT hit binary filename:1",
                "AUDIT hit term Acme filename:2"
            ]
        );

        // An added empty file has no `+++` header: its name comes from the listing alone.
        let mut audit = Audit::new(&["Acme".to_owned()]);
        audit.diff(
            "commit c0ffee ",
            "0\t0\tacme/.keep\0",
            "diff --git acme/.keep acme/.keep\nnew file mode 100644\nindex 0000000..e69de29\n",
        );
        assert_eq!(
            audit.verdict("h"),
            ["AUDIT hit term Acme commit c0ffee filename:1"]
        );
    }

    #[test]
    fn a_type_change_keeps_one_number_for_the_binary_after_it() {
        // The patch splits a type change in two sections, the listing holds one entry.
        let mut audit = Audit::new(&[]);
        audit.diff(
            "",
            "1\t1\tl\0-\t-\tb\0",
            "diff --git l l\ndeleted file mode 120000\n--- l\n+++ /dev/null\n@@ -1 +0,0 @@\n-t\n\
             diff --git l l\nnew file mode 100644\n--- /dev/null\n+++ l\n@@ -0,0 +1 @@\n+me@example.org\n\
             diff --git b b\nBinary files /dev/null and b differ\n",
        );
        assert_eq!(
            audit.verdict("h"),
            [
                "AUDIT hit binary filename:2",
                "AUDIT hit email filename:1:1"
            ]
        );
    }

    #[test]
    fn reads_the_raw_headers_and_the_whole_body_of_a_commit() {
        let own = "Lead <lead@own.example>";
        let raw = "tree c0ffee\nauthor Lead <lead@own.example> 1 +0000\n\
                   committer Eve <eve@foreign.example> 2 +0000\n\
                   mergetag see me@example.org\n gpgsig  x\n\nsubject\nbody\0me@example.org\n";
        let mut audit = Audit::new(&[]);
        audit.commit("c0ffee", raw, own);
        assert_eq!(
            audit.verdict("h"),
            [
                "AUDIT hit email commit c0ffee committer:1",
                "AUDIT hit email commit c0ffee header:4",
                "AUDIT hit email commit c0ffee:3",
            ]
        );
    }

    #[test]
    fn an_octopus_merge_is_a_hit_and_a_spaced_name_keeps_its_number() {
        let mut audit = Audit::new(&[]);
        audit.commit("c0ffee", "tree t\nparent 1\nparent 2\nparent 3\n\nm\n", "");
        assert_eq!(audit.verdict("h"), ["AUDIT hit octopus commit c0ffee"]);

        // Git ends the `+++` header of a name with a space in it with a tab.
        let mut audit = Audit::new(&[]);
        audit.diff(
            "",
            "1\t0\ta b\0",
            "diff --git a b a b\n--- /dev/null\n+++ a b\t\n@@ -0,0 +1 @@\n+me@example.org\n",
        );
        assert_eq!(audit.verdict("h"), ["AUDIT hit email filename:1:1"]);
    }

    #[test]
    fn reads_each_character_of_every_token_class() {
        // Each prefix, the class its tail draws from, and the tail's shortest length.
        let alnum = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        let shapes = [
            ("ghp_ gho_ ghs_ ghu_ ghr_ npm_", alnum.to_owned(), 36),
            ("github_pat_", format!("{alnum}_"), 82),
            (
                "AKIA ASIA",
                "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".to_owned(),
                16,
            ),
            ("AIza", format!("{alnum}_-"), 35),
            ("glpat-", format!("{alnum}_-"), 20),
            (
                "xoxa- xoxb- xoxe- xoxp- xoxr- xoxs- xapp-",
                format!("{alnum}-"),
                20,
            ),
            ("sk_live_ rk_live_", alnum.to_owned(), 24),
            ("sk-", format!("{alnum}_-"), 10),
        ];
        for (prefixes, class, len) in shapes {
            for prefix in prefixes.split(' ') {
                for c in class.chars() {
                    let mut audit = Audit::new(&[]);
                    audit.text("m", &format!("key {prefix}{}", c.to_string().repeat(len)));
                    assert_eq!(audit.verdict("h"), ["AUDIT hit token m:1"], "{prefix}{c}");
                }
            }
        }
    }

    #[test]
    fn a_term_is_a_whole_word_in_any_case() {
        let mut audit = Audit::new(&["Acme".to_owned()]);
        audit.text("m", "acmeish and ACME-corp\nacmes");
        assert_eq!(audit.verdict("h"), ["AUDIT hit term Acme m:1"]);
    }
}
