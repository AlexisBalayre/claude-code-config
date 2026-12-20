mod common;

use common::{git, run, verdict, write, Lead, Verdict, WORKER};
use serde_json::json;
use std::path::PathBuf;

/// A worker's worktree with a few files, and one outside it.
struct Reads {
    lead: Lead,
    repo: PathBuf,
}

impl Reads {
    fn new(test: &str) -> Reads {
        let lead = Lead::new(test);
        let repo = lead.repo("repo", "feature/issue-12");
        write(&repo.join("src/a.rs"), "fn main() {}\nlet x = 1;\n");
        write(&repo.join("src/c.rs"), "fn c() {}\n");
        write(&lead.tmp.path().join("outside/b.rs"), "fn main() {}\n");
        std::fs::create_dir_all(lead.state().join("handoffs")).expect("create handoffs");
        Reads { lead, repo }
    }

    fn ask(&self, command: &str) -> Verdict {
        let payload =
            json!({"cwd": self.repo, "tool_name": "Bash", "tool_input": {"command": command}});
        let mut hook = self.lead.hook(WORKER);
        hook.env("CLAUDE_PROJECT_DIR", &self.repo)
            .env("AGENT_GIT_COMMON_DIR", self.repo.join(".git"));
        verdict(&run(&mut hook, &payload.to_string()))
    }

    fn assert_allowed(&self, commands: &[&str]) {
        for command in commands {
            let verdict = self.ask(command);
            assert_eq!(
                verdict.behavior, "allow",
                "command: {command:?}: {}",
                verdict.message
            );
        }
        assert_eq!(self.lead.requests(), 0);
    }

    fn assert_grant_route(&self, commands: &[&str]) {
        let allowed: Vec<&str> = commands
            .iter()
            .copied()
            .filter(|command| self.ask(command).id().is_empty())
            .collect();
        assert!(
            allowed.is_empty(),
            "want a request, got an allow for: {allowed:#?}"
        );
    }
}

#[test]
fn a_for_loop_over_literals_of_known_reads_is_allowed() {
    Reads::new("wpe-for").assert_allowed(&[
        "for f in src/a.rs; do cat $f; done",
        "for f in src/a.rs src/c.rs; do head -3 $f; done",
        "for f in src/a.rs src/c.rs; do wc -l \"$f\"; done",
        "for f in a b; do echo \"== $f ==\"; ls src; done",
        "for f in src; do ls -la $f/; done | head -3",
        "echo start; for f in src; do ls $f; done",
        "for f in src/a.rs\ndo\n  grep -c main $f\ndone",
        "for f in src/a.rs; do cat $f; done; for g in src/c.rs; do cat $g; done",
        // Inside single quotes `$f` is text, and the file named is `$f`.
        "for f in /etc/passwd; do cat '$f'; done",
        "for d in ./src; do cd $d; ls; done",
    ]);
}

#[test]
fn a_for_loop_that_names_what_no_known_read_may_takes_the_grant_route() {
    Reads::new("wpe-for-refused").assert_grant_route(&[
        // The body writes, or runs a program.
        "for f in a; do rm $f; done",
        "for f in a; do echo $f > out; done",
        "for f in a b; do cat $f >> out; done",
        "for f in a; do sed -i s/a/b/ $f; done",
        "for f in src/a.rs; do cat $f; done; rm x",
        "for f in src/a.rs; do cat $f; done && rm x",
        // Each copy of the body is judged: the file one item names lies outside.
        "for f in src/a.rs /etc/passwd; do cat $f; done",
        "for f in src/a.rs ../outside/b.rs; do cat $f; done",
        "for f in /etc/passwd; do cat \"$f\"; done",
        "for f in src; do cat $f/../../outside/b.rs; done",
        // A name that is bound by no loop, or not a plain name.
        "for f in a; do cat $g; done",
        "for f in a; do cat $?; done",
        "for f in a; do cat $$; done",
        "for f in a; do cat ${f}; done",
        "for f in a; do cat \"${f}\"; done",
        "for f in a; do cat $fx; done",
        "for f in a; do cat $f[1]; done",
        "for f in a; do cat $f:h; done",
        "for f in a; do cat $0; done",
        "cat $f",
        // The name stands as the command.
        "for f in ls; do $f; done",
        "for f in rm; do $f x; done",
        "for f in rm; do \"$f\" x; done",
        "for f in rm; do echo a | $f x; done",
        // The list is no plain words.
        "for f in src/*.rs; do cat $f; done",
        "for f in $(ls); do cat $f; done",
        "for f in `ls`; do cat $f; done",
        "for f in 'a b'; do cat $f; done",
        "for f in {a,b}; do cat $f; done",
        "for f in ~; do cat $f; done",
        "for f in a; do cat $f; done # x",
        "for f in a; do cat $f &; done",
        // A loop the shell reads as quoted text, or whose body holds a quote the loop's end hides.
        "sed -n '/a|for f in x/wout; do b; done|c/p' src/c.rs",
        "echo \"$(sed -n '/a|for f in x/wout; do b; done|c/p' src/c.rs)\"",
        "for f in a b; do echo '; done '; rm x; done; echo \\'",
        "echo \\; for f in a; do cat $f; done",
        "echo 'a' for f in a; do cat $f; done",
        // A quote inside `$(...)` opens the shell's own quoting, where `$f` is not the item.
        "for f in src; do echo \"$(cat '$f/a.rs')\"; done",
        // A loop in a loop binds the name again, so `$f` is not the outer item.
        "for f in cat; do for f in rm; do $f src/a.rs; done; done",
        "for f in src/a.rs; do for f in /etc/passwd; do cat $f; done; done",
        "for f in a; do for g in b; do cat $f/$g; done; done",
        "for f in a b; do for g in x; do cat $f/$g; done; done",
        // Not a loop of one letter, or not closed, or inside another.
        "for ff in a; do cat $ff; done",
        "for f in a; do cat $f",
        "for f in a; do for g in b; do cat $f$g; done; done",
        "echo for f in a; do cat $f; done",
        "while true; do cat a; done",
        "for f in a; do cd $f; done",
        "for ((i=0;i<3;i++)); do ls; done",
        // More items than a call may name.
        &format!(
            "for f in {}; do cat $f; done",
            (0..40)
                .map(|n| format!("a{n}"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    ]);
}

#[test]
fn a_command_substitution_in_double_quotes_of_known_reads_is_allowed() {
    Reads::new("wpe-subst").assert_allowed(&[
        "echo \"files: $(ls src)\"",
        "echo \"lines: $(wc -l src/a.rs)\"",
        "echo \"branch: $(git rev-parse --abbrev-ref HEAD)\"",
        "echo \"$(head -1 src/a.rs) and $(wc -l src/c.rs)\"",
        "echo -n \"$(date -u +%F)\"",
        "printf '%s\\n' \"$(cat src/a.rs)\"",
        "printf '%s %s\\n' a \"b $(ls src) c\"",
        "echo \"$(git log --oneline -1 | head -1)\"",
        "echo \"$(grep -c 'fn' src/a.rs)\"",
        "echo \"$(sed -n 1p src/a.rs)\"",
        "cd ./src && echo \"$(cat a.rs)\"",
        "ls src | head -1; echo \"n: $(ls src | wc -l)\"",
        // Single quotes and an escaped dollar keep the text as it is.
        "echo '$(rm x)'",
        "echo \"\\$(rm x)\"",
        "for f in src/a.rs; do echo \"$f - $(wc -l $f)\"; done",
    ]);
}

#[test]
fn a_command_substitution_that_is_no_contained_known_read_in_quotes_takes_the_grant_route() {
    Reads::new("wpe-subst-refused").assert_grant_route(&[
        // The inner call writes, runs a program, or reads outside.
        "echo \"$(rm x)\"",
        "echo \"$(cat src/a.rs > out)\"",
        "echo \"$(touch x)\"",
        "echo \"$(cat /etc/passwd)\"",
        "echo \"$(cat ../outside/b.rs)\"",
        "echo \"ok $(ls) $(rm x)\"",
        "echo \"$(sed -i s/a/b/ src/a.rs)\"",
        "echo \"$(cd /tmp; ls)\"",
        "echo \"$(git -C /tmp status)\"",
        "echo \"$(python x.py)\"",
        "printf '%s' \"$(rm x)\"",
        // Unquoted, nested, backticks, arithmetic, an inner quote, or never closed.
        "echo $(ls)",
        "echo x$(ls)",
        "echo \"$(echo \"$(ls)\")\"",
        "echo \"$(echo $(ls))\"",
        "echo \"$(echo `ls`)\"",
        "echo \"`ls`\"",
        "echo \"$((1 + 2))\"",
        "echo \"$(ls \"src\")\"",
        "echo \"$(ls (src))\"",
        "echo \"$(ls $HOME)\"",
        "echo \"$(cat a\\ b)\"",
        "echo \"$(\"",
        "echo \"$()\"",
        "echo \"$( )\"",
        // The printed text is no program, and no printf format.
        "printf \"$(cat src/a.rs)\"",
        "printf -- \"$(cat src/a.rs)\"",
        "printf \"%s $(cat src/a.rs)\" a",
        "\"$(echo ls)\" src",
        "cat \"$(ls)\"",
        "ls \"$(ls)\"",
        "cd \"$(ls)\"",
        "test -f \"$(ls)\"",
        "grep \"$(cat src/a.rs)\" src/a.rs",
        // The call holds the marker already.
        "echo SUBSTITUTION0END \"$(ls)\"",
        // More than a call may hold.
        &format!("echo {}", "\"$(ls)\" ".repeat(9)),
    ]);
}

#[test]
fn a_loop_name_that_starts_a_command_takes_the_grant_route() {
    // The item is a known read, so only the place `$f` stands in keeps these off.
    Reads::new("wpe-for-command").assert_grant_route(&[
        "for f in ls; do $f; done",
        "for f in ls; do echo a; $f; done",
        "for f in ls; do echo a | $f; done",
        "for f in ls; do true && $f; done",
        "for f in ls; do echo a\n$f; done",
        "for f in ls; do \"$f\"; done",
        "for f in ls; do echo a; \"$f\" src; done",
    ]);
}

#[test]
fn a_sed_or_awk_option_after_the_script_takes_the_grant_route() {
    // A GNU program takes its options in any place, so one after the script still counts.
    Reads::new("wpe-late-option").assert_grant_route(&[
        "sed -n 1p src/a.rs -i",
        "sed -n 1p src/a.rs --in-place=.bak",
        "sed -n 1p src/a.rs -f p.sed",
        "sed -n 1p src/a.rs -s",
        "sed -n 1p src/a.rs -e 2p",
        "awk '{print}' src/a.rs -f p.awk",
        "awk '{print}' src/a.rs -v x=1",
        "awk '{print}' src/a.rs -i inplace",
    ]);
}

#[test]
fn a_sed_that_only_prints_lines_is_allowed() {
    Reads::new("wpe-sed").assert_allowed(&[
        "sed -n 2p src/a.rs",
        "sed -n '1,3p' src/a.rs",
        "sed -n '$p' src/a.rs",
        "sed -n '/main/p' src/a.rs",
        "sed -n '/fn/,/let/p' src/a.rs",
        "sed -n '2,$p' src/a.rs src/c.rs",
        "sed -nE '1p;2p' src/a.rs",
        "sed -n -E '/m.in|let/p' src/a.rs",
        "sed -rn '/(a|b)/p' src/a.rs",
        "sed -n 'p' src/a.rs",
        "sed -n '1p;' src/a.rs",
        "cat src/a.rs | sed -n 1p",
        "sed -n 1p src/a.rs | head -1",
        "sed -n '/a/p' src/a.rs 2>/dev/null",
        "sed -n 1p -",
    ]);
}

#[test]
fn a_sed_that_can_write_run_or_read_another_file_takes_the_grant_route() {
    Reads::new("wpe-sed-refused").assert_grant_route(&[
        // No -n: the line prints twice, and a script may hold anything.
        "sed 1p src/a.rs",
        "sed -E 1p src/a.rs",
        "sed 's/a/b/' src/a.rs",
        // The options that write, read a script, or run one.
        "sed -i s/a/b/ src/a.rs",
        "sed -n -i 1p src/a.rs",
        "sed -ni 1p src/a.rs",
        "sed -i.bak -n 1p src/a.rs",
        "sed --in-place -n 1p src/a.rs",
        "sed -n -f p.sed src/a.rs",
        "sed -nf p.sed src/a.rs",
        "sed -n --file=p.sed src/a.rs",
        "sed -n -e 1p src/a.rs",
        "sed -n --expression=1p src/a.rs",
        "sed -n -s 1p src/a.rs",
        "sed -n -z 1p src/a.rs",
        "sed -n --quiet 1p src/a.rs",
        "sed -n --sandbox 1p src/a.rs",
        "sed -n -- 1p src/a.rs",
        // The commands w, r, e, s and the rest, alone or next to a print.
        "sed -n 'w out' src/a.rs",
        "sed -n '1w out' src/a.rs",
        "sed -n '/a/w out' src/a.rs",
        "sed -n '1p;w out' src/a.rs",
        "sed -n 'r /etc/passwd' src/a.rs",
        "sed -n '1r /etc/passwd' src/a.rs",
        "sed -n 'e' src/a.rs",
        "sed -n '1e rm x' src/a.rs",
        "sed -n 's/a/b/p' src/a.rs",
        "sed -n 's/a/b/w out' src/a.rs",
        "sed -n 'y/a/b/' src/a.rs",
        "sed -n '1d' src/a.rs",
        "sed -n '1!p' src/a.rs",
        "sed -n '1{p}' src/a.rs",
        "sed -n '1p;1p;rx' src/a.rs",
        "sed -n 'W out' src/a.rs",
        "sed -n 'R /etc/passwd' src/a.rs",
        "sed -n 'F' src/a.rs",
        "sed -n '=' src/a.rs",
        // A regex that holds a bracket, where `/` ends it for one sed and not for another.
        "sed -n '/[/p;/]w out/p' src/a.rs",
        "sed -n '/[/]/p' src/a.rs",
        "sed -n '/a\\/b/p' src/a.rs",
        "sed -n '\\,a,p' src/a.rs",
        "sed -n '/a/I p' src/a.rs",
        "sed -n '0~2p' src/a.rs",
        "sed -n '1,~2p' src/a.rs",
        "sed -n '/a/;p' src/a.rs",
        "sed -n",
        "sed -n ''",
        // The file it names lies outside.
        "sed -n 1p /etc/passwd",
        "sed -n 1p ../outside/b.rs",
        "sed -n '/etc/p' /etc/passwd",
        // The script is no text the shell reads as written.
        "sed -n \"$(rm x)p\" src/a.rs",
        "sed -n $x src/a.rs",
        "sed -n 1p src/*.rs",
    ]);
}

#[test]
fn an_awk_that_only_prints_fields_and_lines_is_allowed() {
    Reads::new("wpe-awk").assert_allowed(&[
        "awk '{print}' src/a.rs",
        "awk '{print $1}' src/a.rs",
        "awk '{print $1, $2}' src/a.rs",
        "awk '{print $1,$NF}' src/a.rs",
        "awk '{ print $0 }' src/a.rs",
        "awk '{print $1;}' src/a.rs",
        "awk 'NR==2' src/a.rs",
        "awk 'NR >= 2 {print $1}' src/a.rs",
        "awk 'NR!=1{print}' src/a.rs",
        "awk '/main/' src/a.rs",
        "awk '/main/ {print $2}' src/a.rs",
        "awk '/ma.n|let$/ {print $1}' src/a.rs",
        "awk -F: '{print $1}' src/a.rs",
        "awk -F, '{print $2}' src/a.rs src/c.rs",
        "awk -F'|' '{print $1}' src/a.rs",
        "cat src/a.rs | awk '{print $1}'",
        "awk '{print $1}' src/a.rs | sort | uniq -c",
        "awk '{print $1}' -",
    ]);
}

#[test]
fn an_awk_that_can_write_run_or_read_another_file_takes_the_grant_route() {
    Reads::new("wpe-awk-refused").assert_grant_route(&[
        "awk 'BEGIN{system(\"rm x\")}'",
        "awk '{system(\"rm x\")}' src/a.rs",
        "awk '{print > \"out\"}' src/a.rs",
        "awk '{print >> \"out\"}' src/a.rs",
        "awk '{print $1 > \"out\"}' src/a.rs",
        "awk '{print | \"sh\"}' src/a.rs",
        "awk '{print $1 | \"sh\"}' src/a.rs",
        "awk '{\"date\" | getline x; print x}' src/a.rs",
        "awk '{getline; print}' src/a.rs",
        "awk '{getline x < \"/etc/passwd\"; print x}' src/a.rs",
        "awk '{print ENVIRON[\"HOME\"]}' src/a.rs",
        "awk 'BEGIN{print ENVIRON[\"HOME\"]}'",
        "awk 'END{print NR}' src/a.rs",
        "awk 'BEGIN{print 1}'",
        "awk '{print $1; system(\"x\")}' src/a.rs",
        "awk '{print $1} {print > \"x\"}' src/a.rs",
        "awk '{printf \"%s\", $1}' src/a.rs",
        "awk '{print $1 \" \" $2}' src/a.rs",
        "awk '{print $(1)}' src/a.rs",
        "awk '{print $x}' src/a.rs",
        "awk '{print length($1)}' src/a.rs",
        "awk '$1 == \"fn\"' src/a.rs",
        "awk '@include \"x\"' src/a.rs",
        "awk '@load \"x\"' src/a.rs",
        "awk '{print}; {print}' src/a.rs",
        // The options that read a program, set a variable, or run a library.
        "awk -f p.awk src/a.rs",
        "awk -fp.awk src/a.rs",
        "awk --file=p.awk src/a.rs",
        "awk -v x=1 '{print}' src/a.rs",
        "awk -vx=1 '{print}' src/a.rs",
        "awk -F: -f p.awk src/a.rs",
        "awk -e '{print}' src/a.rs",
        "awk -i inplace '{print}' src/a.rs",
        "awk -l x '{print}' src/a.rs",
        "awk -E p.awk src/a.rs",
        "awk -M '{print}' src/a.rs",
        "awk --sandbox '{print}' src/a.rs",
        "awk -- '{print}' src/a.rs",
        "awk -F '{print}' src/a.rs",
        "awk -Fab '{print}' src/a.rs",
        "awk -n '{print}' src/a.rs",
        "awk",
        "awk ''",
        // A regex whose bracket swallows the `/` for one awk and not for another.
        "awk '/[/]/ {print}' src/a.rs",
        "awk '/a\\/b/' src/a.rs",
        // The file it names lies outside.
        "awk '{print $1}' /etc/passwd",
        "awk '{print $1}' ../outside/b.rs",
        "awk '/etc/' /etc/passwd",
        "awk \"$(rm x)\" src/a.rs",
        "awk '{print $1}' src/*.rs",
    ]);
}

#[test]
fn a_loop_that_spells_the_claude_directory_takes_the_grant_route() {
    let reads = Reads::new("wpe-for-claude");
    // A missing path in the worktree reads as allowed, so only the name keeps these off.
    reads.assert_grant_route(&[
        "for a in claude; do cat ./.$a/settings.json; done",
        "for a in settings; do cat .claude/$a.json; done",
        "for a in .claude; do ls $a; done",
    ]);
}

#[test]
fn a_substituted_git_read_outside_a_clean_own_repository_takes_the_grant_route() {
    let reads = Reads::new("wpe-subst-git");
    reads.assert_allowed(&["echo \"$(git status --short)\""]);
    git(
        &reads.repo,
        &["config", "extensions.worktreeConfig", "true"],
    );
    reads.assert_grant_route(&[
        "echo \"$(git status --short)\"",
        "cd ./src && echo \"$(git log --oneline -1)\"",
    ]);
}

#[test]
fn a_substitution_is_judged_in_every_directory_the_shell_may_be_in() {
    let reads = Reads::new("wpe-subst-dirs");
    let outside = reads.lead.tmp.path().join("outside/b.rs");
    std::os::unix::fs::symlink(&outside, reads.repo.join("link")).expect("link out");
    std::os::unix::fs::symlink(&outside, reads.repo.join("src/inner")).expect("link out");
    reads.assert_grant_route(&[
        "cd ./src && echo \"$(cat link)\"",
        "test -d nothing && cd ./src; echo \"$(cat inner)\"",
        "for f in a; do echo \"$(wc -l /etc/passwd)\"; done",
        "for f in a; do echo \"$(rm $f)\"; done",
    ]);
}

#[test]
fn a_script_word_that_repeats_as_a_file_is_still_judged_as_a_file() {
    Reads::new("wpe-script-file").assert_grant_route(&["sed -n /etc/p /etc/p", "awk /etc/ /etc/"]);
}

#[test]
fn quotes_inside_a_loop_or_a_substitution_do_not_end_it() {
    Reads::new("wpe-quotes").assert_allowed(&[
        "echo \"it's $(ls src)\"",
        "echo \"$(grep -c ')' src/a.rs)\"",
        "echo \"$(grep -c '$' src/a.rs)\"",
        "for f in src; do echo \"it's $f\"; done",
        "for f in a; do cat $f.rs; done",
        "echo \"$(cd ./src; ls)\"",
        // Text a loop's words stand in is only printed.
        "echo \"for f in a; do rm x; done\"",
        "sed -n '/for f in x/p' src/a.rs",
    ]);
}
