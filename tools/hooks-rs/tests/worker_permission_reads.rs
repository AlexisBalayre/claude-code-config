mod common;

use common::{git, git_stdout, run, verdict, write, Lead, Verdict, WORKER};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const DATE: &str = "$(date -u +'%Y-%m-%d %H:%M')";

/// Hold a worker's worktree, with a Rust file, a subdirectory and a directory outside it.
struct Reads {
    lead: Lead,
    repo: PathBuf,
}

impl Reads {
    fn new(test: &str) -> Reads {
        let lead = Lead::new(test);
        let repo = lead.repo("repo", "feature/issue-12");
        write(&repo.join("src/a.rs"), "fn main() {}\n");
        write(&lead.tmp.path().join("outside/b.rs"), "fn main() {}\n");
        std::os::unix::fs::symlink("../outside", repo.join("away")).expect("link outside");
        // Directories `cd` would read as an option, so only its own check refuses them.
        for name in ["-P", "+1"] {
            std::fs::create_dir(repo.join(name)).expect("create the directory");
        }
        std::fs::create_dir_all(lead.state().join("handoffs")).expect("create handoffs");
        Reads { lead, repo }
    }

    fn ask_as(&self, cwd: &Path, tool: &str, input: Value) -> Verdict {
        let payload = json!({"cwd": cwd, "tool_name": tool, "tool_input": input});
        let mut hook = self.lead.hook(WORKER);
        hook.env("CLAUDE_PROJECT_DIR", &self.repo)
            .env("AGENT_GIT_COMMON_DIR", self.repo.join(".git"));
        verdict(&run(&mut hook, &payload.to_string()))
    }

    fn ask(&self, command: &str) -> Verdict {
        self.ask_as(&self.repo, "Bash", json!({"command": command}))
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

    /// Assert each call is refused with a request a grant can follow.
    fn assert_grant_route(&self, commands: &[&str]) {
        for command in commands {
            let verdict = self.ask(command);
            assert!(
                !verdict.id().is_empty(),
                "command: {command:?}: want a request, got {} {}",
                verdict.behavior,
                verdict.message
            );
        }
    }

    /// Assert each call is refused with no grant route.
    fn assert_users_own(&self, commands: &[&str]) {
        for command in commands {
            let verdict = self.ask(command);
            assert_eq!(verdict.behavior, "deny", "command: {command:?}");
            assert!(
                verdict.message.contains("no grant route"),
                "command: {command:?}: {}",
                verdict.message
            );
        }
        assert_eq!(self.lead.requests(), 0);
    }

    fn handoff(&self, name: &str) -> String {
        self.lead
            .state()
            .join("handoffs")
            .join(name)
            .display()
            .to_string()
    }

    fn own_handoff(&self) -> String {
        self.handoff(&format!("2026-12-01-{WORKER}.md"))
    }
}

#[test]
fn a_known_read_is_allowed_with_no_request() {
    Reads::new("wpk-read").assert_allowed(&[
        "true",
        "cat src/a.rs",
        "grep -n main src/a.rs",
        "egrep 'a|b' src/a.rs",
        "fgrep main src/a.rs",
        "jq -r '.a | length > 0' a.json",
        "head -3 src/a.rs",
        "tail -n 3 src/a.rs",
        "wc -l src/a.rs",
        "ls -la src",
        "diff a b",
        "echo done",
        "git status",
        "git status --porcelain",
        "git --no-pager status -s",
        "git log --oneline -3",
        "git -c core.pager=cat diff",
        "sort a",
        "sort -rnu -k2,2 -t : a",
        "sort -k 2 -t: a",
        "uniq",
        "uniq -c a",
        "uniq -f 1 -s 2 a",
        "cut -d: -f1 a",
        "tr a-z A-Z",
        "readlink -f src",
        "basename src/a.rs .rs",
        "dirname src/a.rs",
        "test -f src/a.rs",
        "test ! -d src",
        "[ -n \"x\" ]",
        "[ a = b ]",
        "[ a != b ]",
        "date",
        "date -u +%F",
        "date -u +'%Y-%m-%d %H:%M'",
        "pwd",
        "printf '%s %%\\n' a",
        "printf -- done",
    ]);
}

#[test]
fn a_pipe_or_chain_of_known_reads_is_allowed() {
    Reads::new("wpk-chain").assert_allowed(&[
        "git status | sort | uniq -c | cut -c1-9 | tr -d ' ' | wc -l",
        "cat a || echo none && ls; pwd",
        "cat a 2>/dev/null | head -1 2>&1",
        "ls 2>&1; ls 2>/dev/null\nls",
        "ls &&\n  pwd\n",
        "grep \"a\\|b\" src/a.rs",
        "echo \"a\\\"; rm x; \\\"b\"",
        "set -euo pipefail\ncd src && cat a.rs",
        "set -e; set -u; set -o pipefail; set +e; set -o errexit -o nounset; ls",
        "cd . && ls",
        "cd src; pwd",
    ]);
    let reads = Reads::new("wpk-chain-absolute");
    let inside = format!("cd {}/src && ls", reads.repo.display());
    reads.assert_allowed(&[&inside]);
}

#[test]
fn a_call_the_shell_could_read_otherwise_takes_the_grant_route() {
    Reads::new("wpk-parse").assert_grant_route(&[
        "echo $HOME",
        "echo \"$HOME\"",
        "echo `rm x`",
        "echo \"`rm x`\"",
        "echo $(rm x)",
        "echo # '\nrm x\n# '",
        "echo a#b",
        "echo \\\nrm x",
        "echo \\; rm x",
        "ls *.rs",
        "ls a?",
        "ls [ab]",
        "ls a[",
        "sort {-o,out} a",
        "ls ~",
        "ls ^a",
        "echo =rm",
        "echo a!",
        "cat < a",
        "cat <<EOF\nx\nEOF",
        "echo x > out",
        "echo x >> out",
        "echo x >/dev/null",
        "ls 2>out",
        "ls 2>/dev/nullx",
        "ls 2>&12",
        "ls 2>&1x",
        "ls a2>/dev/null",
        "ls &>/dev/null",
        "ls & rm x",
        "ls |& cat",
        "(ls)",
        "cat <(ls)",
        "{ ls; }",
        "ls\r\nrm x",
        "ls\u{a0}-la",
        "echo \"a\\\\\"; rm x; echo \"b\"",
        ";",
    ]);
}

#[test]
fn a_call_with_an_open_quote_is_not_allowed() {
    let reads = Reads::new("wpk-open-quote");
    for command in ["echo 'open", "echo \"open"] {
        assert_eq!(reads.ask(command).behavior, "deny", "command: {command:?}");
    }
}

#[test]
fn a_command_outside_the_known_reads_takes_the_grant_route() {
    Reads::new("wpk-unknown").assert_grant_route(&[
        "rm x",
        "ls && rm x",
        "rm x | cat",
        "awk '{print}' a",
        "sed -n 1p a",
        "python x.py",
        "python3 -c 'print(1)'",
        "bash x.sh",
        "./x.sh",
        "/bin/cat a",
        "env cat a",
        "PATH=. cat a",
        "rg main",
        "tee out",
        "xargs cat",
        "if true; then ls; fi",
        "git",
        "git branch x",
        "git checkout a",
        "git -c core.pager=sh log",
        "git -C /tmp status",
        "git diff --output=x",
        "git diff --o=x",
        "git log --oneline --output=x",
        "git grep -Ocat a",
        "jq -n env",
        "jq -n '$ENV.HOME'",
        "jq -n 'include \"x\"; f'",
        "jq -n 'import \"x\" as x; 1'",
        "jq -f prog.jq a.json",
        "jq -nf prog.jq",
        "jq --from-file prog.jq",
        "jq -n \"en\\\nv\"",
    ]);
}

#[test]
fn an_option_that_lets_a_listed_program_write_or_run_takes_the_grant_route() {
    Reads::new("wpk-options").assert_grant_route(&[
        "sort -o out a",
        "sort -oout a",
        "sort -ro out a",
        "sort a -o out",
        "sort --output=out a",
        "sort --o=out a",
        "sort --compress-program=sh a",
        "sort -T /tmp a",
        "sort -S 1 a",
        "sort -k2 -o out",
        "sort -t: -o out",
        "uniq -f",
        "printf -- '%d' a",
        "set -",
        "uniq a out",
        "uniq -c a out",
        "uniq - out",
        "uniq -f 1 a out",
        "uniq -f x out",
        "uniq --skip-fields 1 a",
        "date -s 2020",
        "date 010100002020",
        "date --set=2020",
        "date -u -r a",
        "printf -v PATH x",
        "printf '%d' 'a[1]'",
        "printf '%s %i' a b",
        "printf '%*s' 1 a",
        "printf '%'",
        "printf",
        "test 1 -eq 1",
        "[ 'a[1]' -gt 0 ]",
        "test -v 'a[1]'",
        "test -t 1",
        "[ -f a",
        "set",
        "set -- a",
        "set -A path .",
        "set -x",
        "set -o allexport",
        "set -o",
        "set a",
    ]);
}

#[test]
fn a_cd_that_can_leave_the_worktree_takes_the_grant_route() {
    let reads = Reads::new("wpk-cd");
    let outside = format!("cd {}/outside && ls", reads.lead.tmp.path().display());
    reads.assert_grant_route(&[
        &outside,
        "cd / && ls",
        "cd .. && ls",
        "cd src/.. && ls",
        "cd away && ls",
        "cd missing && ls",
        "cd src/a.rs && ls",
        "cd && ls",
        "cd - && ls",
        "cd -P src && ls",
        "cd -P && ls",
        "cd +1 && ls",
        "cd src . && ls",
        "cd src && cd src",
    ]);
}

#[test]
fn rustfmt_check_of_a_file_in_the_worktree_is_allowed() {
    let reads = Reads::new("wpk-rustfmt");
    let absolute = format!("rustfmt --check {}/src/a.rs", reads.repo.display());
    reads.assert_allowed(&[
        "rustfmt --check src/a.rs",
        "rustfmt --edition 2021 --check src/a.rs",
        "rustfmt --check --edition=2021 src/a.rs",
        "cd src && rustfmt --check a.rs",
        &absolute,
    ]);
}

#[test]
fn any_other_rustfmt_call_takes_the_grant_route() {
    let reads = Reads::new("wpk-rustfmt-other");
    let outside = format!(
        "rustfmt --check {}/outside/b.rs",
        reads.lead.tmp.path().display()
    );
    // A file named like an option, which only the option check refuses.
    write(&reads.repo.join("--emit=files"), "");
    reads.assert_grant_route(&[
        &outside,
        "rustfmt --check --emit=files src/a.rs",
        "rustfmt src/a.rs",
        "rustfmt --edition 2021 src/a.rs",
        "rustfmt --check",
        "rustfmt --check away/b.rs",
        "rustfmt --check ../outside/b.rs",
        "rustfmt --check missing.rs",
        "rustfmt --check src",
        "rustfmt --check --emit files src/a.rs",
        "rustfmt --check --config x=1 src/a.rs",
        "rustfmt --check --print-config default out",
        "rustfmt --check --edition src/a.rs",
        "rustfmt --check --edition=x src/a.rs",
        "rustfmt --check --edition x src/a.rs",
        "rustfmt --check --edition= src/a.rs",
    ]);
}

#[test]
fn rustfmt_under_a_toolchain_file_takes_the_grant_route() {
    for (name, command) in [
        ("rust-toolchain", "rustfmt --check src/a.rs"),
        ("src/rust-toolchain.toml", "cd src && rustfmt --check a.rs"),
    ] {
        let reads = Reads::new("wpk-toolchain");
        write(&reads.repo.join(name), "[toolchain]\npath = \"x\"\n");
        reads.assert_grant_route(&[command]);
    }
    // rustup searches the directories above the one the call runs from.
    let reads = Reads::new("wpk-toolchain-above");
    write(&reads.repo.join("rust-toolchain"), "x\n");
    let input = json!({"command": "rustfmt --check a.rs"});
    let verdict = reads.ask_as(&reads.repo.join("src"), "Bash", input);
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
    let reads = Reads::new("wpk-toolchain-outside");
    let command = format!("rustfmt --check {}/src/a.rs", reads.repo.display());
    let outside = reads.lead.tmp.path();
    let verdict = reads.ask_as(outside, "Bash", json!({"command": command}));
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_git_read_of_another_repository_takes_the_grant_route() {
    let reads = Reads::new("wpk-git-other");
    git(&reads.repo, &["init", "-q", "nested"]);
    let nested = reads.repo.join("nested");
    git(&nested, &["config", "core.fsmonitor", "./run.sh"]);
    reads.assert_grant_route(&["cd nested && git status", "ls; cd nested; git diff | wc -l"]);
    let input = json!({"command": "git status"});
    let verdict = reads.ask_as(reads.lead.tmp.path(), "Bash", input);
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_git_read_in_a_linked_worktree_is_allowed_until_its_links_name_another_repository() {
    let mut reads = Reads::new("wpk-git-linked");
    git(
        &reads.repo,
        &["worktree", "add", "-q", "../tree", "-b", "t"],
    );
    let main = std::mem::replace(&mut reads.repo, reads.lead.tmp.path().join("tree"));
    write(&reads.repo.join("src/a.rs"), "fn main() {}\n");
    let ask = |command: &str| {
        let input = json!({"command": command});
        let payload = json!({"cwd": reads.repo, "tool_name": "Bash", "tool_input": input});
        let mut hook = reads.lead.hook(WORKER);
        hook.env("CLAUDE_PROJECT_DIR", &reads.repo)
            .env("AGENT_GIT_COMMON_DIR", main.join(".git"));
        verdict(&run(&mut hook, &payload.to_string()))
    };
    for command in ["git status", "cd src && git log --oneline -1"] {
        let verdict = ask(command);
        assert_eq!(verdict.behavior, "allow", "{}", verdict.message);
    }

    git(reads.lead.tmp.path(), &["init", "-q", "planted"]);
    let planted = reads.lead.tmp.path().join("planted");
    git(&planted, &["config", "core.fsmonitor", "./run.sh"]);
    let planted = planted.join(".git").display().to_string();
    let commondir = main.join(".git/worktrees/tree/commondir");
    let real = std::fs::read_to_string(&commondir).expect("read commondir");
    write(&commondir, &format!("{planted}\n"));
    assert!(!ask("git status").id().is_empty(), "a planted commondir");
    write(&commondir, &real);
    write(&reads.repo.join(".git"), &format!("gitdir: {planted}\n"));
    assert!(!ask("git status").id().is_empty(), "a planted .git file");
}

#[test]
fn a_git_read_with_no_own_repository_named_takes_the_grant_route() {
    let reads = Reads::new("wpk-git-unnamed");
    let input = json!({"command": "git status"});
    let payload = json!({"cwd": reads.repo, "tool_name": "Bash", "tool_input": input});
    for common in [None, Some(""), Some("/nonexistent")] {
        let mut hook = reads.lead.hook(WORKER);
        if let Some(common) = common {
            hook.env("AGENT_GIT_COMMON_DIR", common);
        }
        let verdict = verdict(&run(&mut hook, &payload.to_string()));
        assert!(!verdict.id().is_empty(), "{common:?}: {}", verdict.message);
    }
}

#[test]
fn a_git_read_where_the_worktree_config_is_on_takes_the_grant_route() {
    let reads = Reads::new("wpk-git-worktree-config");
    git(
        &reads.repo,
        &["config", "extensions.worktreeConfig", "true"],
    );
    reads.assert_grant_route(&["git status"]);
}

#[test]
fn a_git_read_of_a_checkout_with_a_submodule_takes_the_grant_route() {
    let reads = Reads::new("wpk-git-submodule");
    let head = git_stdout(&reads.repo, &["rev-parse", "HEAD"]);
    let entry = format!("160000,{head},sub");
    git(
        &reads.repo,
        &["update-index", "--add", "--cacheinfo", &entry],
    );
    // A file listed ahead of the submodule, so the whole listing has to be read.
    git(&reads.repo, &["add", "src/a.rs"]);
    reads.assert_grant_route(&["git status", "cd src && git diff"]);
}

#[test]
fn a_git_read_after_a_cd_the_shell_may_not_take_is_judged_where_it_may_run() {
    let reads = Reads::new("wpk-cd-skipped");
    git(&reads.repo, &["init", "-q", "nested"]);
    let nested = reads.repo.join("nested");
    git(&nested, &["config", "core.fsmonitor", "./run.sh"]);
    let root = reads.repo.display();
    for command in [
        format!("cd {root} | git status"),
        format!("true || cd {root} && git status"),
        format!("test -f missing && cd {root}; git status"),
    ] {
        let verdict = reads.ask_as(&nested, "Bash", json!({"command": command}));
        assert!(!verdict.id().is_empty(), "{command}: {}", verdict.message);
    }
    // With the first `cd` skipped, the second enters the other repository.
    std::fs::create_dir_all(reads.repo.join("src/nested")).expect("create the directory");
    reads.assert_grant_route(&["true || cd src && cd nested; git status"]);
}

#[test]
fn a_rustfmt_after_a_cd_the_shell_may_not_take_is_judged_where_it_may_run() {
    let reads = Reads::new("wpk-cd-toolchain");
    write(&reads.repo.join("src/rust-toolchain"), "x\n");
    let command = format!(
        "cd {root} | rustfmt --check {root}/src/a.rs",
        root = reads.repo.display()
    );
    let from = reads.repo.join("src");
    let verdict = reads.ask_as(&from, "Bash", json!({"command": command}));
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_read_that_names_the_settings_or_the_claude_directory_takes_the_grant_route() {
    Reads::new("wpk-settings").assert_grant_route(&[
        "cat .claude/settings.json",
        "grep -n ask .claude/settings.local.json | sort",
        "git status .claude/settings.json",
        "ls .claude",
        "cd . && wc -l .claude/settings.json",
    ]);
}

#[test]
fn a_write_under_the_claude_directory_is_still_refused_or_takes_the_grant_route() {
    let reads = Reads::new("wpk-claude-write");
    reads.assert_users_own(&[
        "sort -o .claude/settings.json a",
        "uniq a .claude/settings.json",
        "sort {-o,.claude/settings.json} a",
        "printf x > .claude/settings.json",
        "set -e; cp a .claude/settings.json",
        "cd /tmp && cat .claude/settings.json",
    ]);
    reads.assert_grant_route(&["cp a .claude/skills/x.md", "sort -o .claude/skills/x.md a"]);
}

#[test]
fn a_settings_refusal_after_a_cd_names_the_writer_and_not_the_cd() {
    let verdict = Reads::new("wpk-writer").ask("cd src && cp a .claude/settings.json");
    assert!(
        verdict.message.contains("segment: cp a"),
        "{}",
        verdict.message
    );
}

#[test]
fn a_cd_that_cdpath_could_send_elsewhere_takes_the_grant_route() {
    let mut reads = Reads::new("wpk-cdpath");
    let ask = |reads: &mut Reads, cdpath: &str, command: String| {
        let input = json!({"command": command});
        let payload = json!({"cwd": reads.repo, "tool_name": "Bash", "tool_input": input});
        let mut hook = reads.lead.hook(WORKER);
        hook.env("CLAUDE_PROJECT_DIR", &reads.repo)
            .env("CDPATH", cdpath);
        verdict(&run(&mut hook, &payload.to_string()))
    };
    let other = ask(&mut reads, "/usr", "cd src && ls".to_owned());
    assert!(!other.id().is_empty(), "{}", other.message);
    let absolute = format!("cd {}/src && ls", reads.repo.display());
    for (cdpath, command) in [
        ("/usr", "cd ./src && ls".to_owned()),
        ("/usr", absolute),
        ("", "cd src && ls".to_owned()),
    ] {
        let verdict = ask(&mut reads, cdpath, command);
        assert_eq!(verdict.behavior, "allow", "{}", verdict.message);
    }
}

#[test]
fn a_read_from_inside_the_claude_directory_takes_the_grant_route() {
    let reads = Reads::new("wpk-inside-claude");
    let cwd = reads.repo.join(".claude");
    std::fs::create_dir(&cwd).expect("create the directory");
    let verdict = reads.ask_as(&cwd, "Bash", json!({"command": "ls"}));
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_read_of_a_file_outside_the_worktree_takes_the_grant_route() {
    let reads = Reads::new("wpk-outside");
    let tmp = reads.lead.tmp.path().display().to_string();
    write(&reads.lead.tmp.path().join("home/.ssh/id_ed25519"), "k\n");
    let link = |target: &str, name: &str| {
        std::os::unix::fs::symlink(target, reads.repo.join(name)).expect("create the link");
    };
    link("../outside/b.rs", "link.rs");
    link("../gone", "dangling");
    link("../../outside/b.rs", "src/-l");
    reads.assert_grant_route(&[
        "cat ~/.ssh/id_ed25519",
        &format!("cat {tmp}/home/.ssh/id_ed25519"),
        &format!("head -1 {tmp}/home/.ssh/id_ed25519 | wc -c"),
        &format!("cat src/a.rs {tmp}/outside/b.rs"),
        &format!("cat {tmp}/missing"),
        "cat /etc/hosts",
        "cat ../outside/b.rs",
        "cat src/../../outside/b.rs",
        "cat missing/../../outside/b.rs",
        "cat link.rs",
        "cat away/b.rs",
        "cat away/missing",
        "cat dangling",
        "cd src && cat -l",
        "cd src | cat -l",
        "cd src | cat link.rs",
        "ls /tmp",
        "grep -r k away",
        "jq -n --rawfile k ../outside/b.rs 1",
        "git diff --no-index ../outside/b.rs src/a.rs",
        "git blame --contents=../outside/b.rs src/a.rs",
        "diff src src",
        "diff src/a.rs src",
        "test -f ../outside/b.rs",
        "sort ../outside/b.rs",
        "rustfmt --check src/a.rs link.rs",
    ]);
    for command in ["ls", "grep -r k", "cat b.rs"] {
        let input = json!({"command": command});
        let verdict = reads.ask_as(&reads.lead.tmp.path().join("outside"), "Bash", input);
        assert!(!verdict.id().is_empty(), "{command}: {}", verdict.message);
    }
}

#[test]
fn an_option_that_opens_an_unnamed_file_takes_the_grant_route() {
    Reads::new("wpk-unnamed-file").assert_grant_route(&[
        "grep -f src/a.rs src/a.rs",
        "grep -nfx src/a.rs",
        "grep -R k .",
        "grep -rS k .",
        "grep --dereference-recursive k .",
        "grep --filter=x k src/a.rs",
        "grep --pager k src/a.rs",
        "egrep --save-config=x k",
        "diff -Xx a b",
        "diff -l a b",
        "diff --paginate a b",
        "wc --files0-from=src/a.rs",
        "wc --files0=src/a.rs",
        "git grep -fx",
        "git blame -Sx src/a.rs",
        "git ls-files -Xx",
    ]);
}

#[test]
fn a_read_of_a_file_in_the_worktree_or_an_own_handoff_is_allowed() {
    let reads = Reads::new("wpk-contained");
    let own = reads.own_handoff();
    write(Path::new(&own), "STATUS\n");
    std::os::unix::fs::symlink("src/a.rs", reads.repo.join("near.rs")).expect("link inside");
    let root = reads.repo.display();
    reads.assert_allowed(&[
        &format!("cat {own} | tail -1"),
        &format!("cat {root}/src/a.rs near.rs"),
        "cd src && cat a.rs",
        "cat src/../src/a.rs",
        "grep -rn -A2 -e main --include=a.rs --color=never src",
        "diff -u -U3 --brief src/a.rs near.rs",
        "git blame -L 1,1 src/a.rs",
        "git log -Smain --oneline",
        "echo /etc/hosts",
        "basename /etc/hosts",
    ]);
}

#[test]
fn a_read_of_any_other_file_in_the_state_directory_takes_the_grant_route() {
    let reads = Reads::new("wpk-contained-state");
    let other = reads.handoff("2026-12-01-w6-13.md");
    write(Path::new(&other), "x\n");
    let linked = reads.own_handoff();
    std::os::unix::fs::symlink("2026-12-01-w6-13.md", &linked).expect("link the handoff");
    let missing = reads.handoff(&format!("2026-11-30-{WORKER}.md"));
    let handoffs = reads.handoff("");
    reads.assert_grant_route(&[
        &format!("cat {other}"),
        &format!("cat {linked}"),
        &format!("cat {missing}"),
        &format!("grep -r x {handoffs}"),
    ]);
}

#[test]
fn a_read_that_asks_to_leave_the_sandbox_takes_the_grant_route() {
    let reads = Reads::new("wpk-unsandboxed");
    let input = json!({"command": "ls", "dangerouslyDisableSandbox": true});
    let verdict = reads.ask_as(&reads.repo, "Bash", input);
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_tool_that_is_not_bash_gets_no_standing_allow_for_a_read_command() {
    let reads = Reads::new("wpk-tool");
    let verdict = reads.ask_as(&reads.repo, "Monitor", json!({"command": "ls"}));
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_status_line_appended_to_the_own_handoff_is_allowed() {
    let reads = Reads::new("wpk-status");
    let own = reads.own_handoff();
    let canonical = std::fs::canonicalize(reads.lead.state())
        .expect("the state directory")
        .join(format!("handoffs/2026-12-01-{WORKER}.md"));
    write(&canonical, "STATUS 2026-12-01 09:00: #1 first\n");
    reads.assert_allowed(&[
        &format!("echo \"STATUS {DATE}: #1 pushed; next: wait\" >> {own}"),
        &format!("echo \"STATUS {DATE}: #1 it's (done) & <ok> | *\" >> {own}\n"),
        &format!("echo \"STATUS {DATE}: #1 gh pr merge is the user's\" >> {own}"),
        &format!("echo \"{DATE}\" >> {}", canonical.display()),
        &format!("echo \"STATUS $(date -u +'%F %T'): x\" >> {own}"),
    ]);
}

#[test]
fn the_first_status_line_of_a_new_handoff_is_allowed() {
    let reads = Reads::new("wpk-status-first");
    let own = reads.own_handoff();
    reads.assert_allowed(&[&format!("echo \"STATUS {DATE}: x\" >> {own}")]);
}

#[test]
fn a_status_line_that_names_the_settings_is_not_allowed() {
    let reads = Reads::new("wpk-status-settings");
    let own = reads.own_handoff();
    reads.assert_users_own(&[&format!(
        "echo \"STATUS {DATE}: see .claude/settings.json\" >> {own}"
    )]);
}

#[test]
fn an_append_in_any_other_shape_is_not_allowed() {
    let reads = Reads::new("wpk-status-shape");
    let own = reads.own_handoff();
    let line = format!("\"STATUS {DATE}: x\"");
    let other = reads.handoff("2026-12-01-w6-13.md");
    let longer = reads.handoff(&format!("2026-12-01-x{WORKER}.md"));
    let nested = reads.handoff(&format!("2026-12-01-a/../2026-12-01-{WORKER}.md"));
    let undated = reads.handoff(&format!("notes-{WORKER}.md"));
    let misdated = reads.handoff(&format!("abcd-ef-gh-{WORKER}.md"));
    let elsewhere = format!("{}/2026-12-01-{WORKER}.md", reads.repo.display());
    let short = reads.handoff(&format!("2026-12-0-{WORKER}.md"));
    let commands = [
        format!("echo {line} >> {short}"),
        format!("echo {line} >> {other}"),
        format!("echo {line} >> {longer}"),
        format!("echo {line} >> {nested}"),
        format!("echo {line} >> {undated}"),
        format!("echo {line} >> {misdated}"),
        format!("echo \"STATUS {DATE}: a\u{1b}b\" >> {own}"),
        format!("echo {line} >> {elsewhere}"),
        format!("echo {line} > {own}"),
        format!("echo {line} >> {own}; rm x"),
        format!("echo {line} >> {own}\nrm x"),
        format!("echo {line} >> {own} >> {other}"),
        format!("echo {line} >> {own} {other}"),
        format!("echo {line} | tee -a {own}"),
        format!("rm x; echo {line} >> {own}"),
        format!("printf {line} >> {own}"),
        format!("echo -n {line} >> {own}"),
        format!("echo {line} x >> {own}"),
        format!("echo \"STATUS {DATE}: $HOME\" >> {own}"),
        format!("echo \"STATUS {DATE}: `rm x`\" >> {own}"),
        format!("echo \"STATUS {DATE}: {DATE}\" >> {own}"),
        format!("echo \"STATUS {DATE}: a\\\"; rm x; \\\"\" >> {own}"),
        format!("echo \"STATUS {DATE}: a\\nb\" >> {own}"),
        format!("echo \"STATUS {DATE}: a\nb\" >> {own}"),
        format!("echo \"STATUS {DATE}: a\" \"b\" >> {own}"),
        format!("echo \"STATUS $(rm x): y\" >> {own}"),
        format!("echo \"STATUS $(date +%F): y\" >> {own}"),
        format!("echo \"STATUS $(date -u +'%n'): y\" >> {own}"),
        format!("echo \"STATUS $(date -u +'%F'; rm x): y\" >> {own}"),
        format!("echo \"STATUS $(date -u +'%F' -f x): y\" >> {own}"),
        format!("echo \"STATUS {DATE}: y\" >> $HOME/2026-12-01-{WORKER}.md"),
    ];
    let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
    for command in &commands {
        let verdict = reads.ask(command);
        assert_eq!(verdict.behavior, "deny", "command: {command:?}");
    }
}

#[test]
fn an_append_to_another_workers_handoff_takes_the_grant_route() {
    let reads = Reads::new("wpk-status-other");
    let other = reads.handoff("2026-12-01-w6-13.md");
    reads.assert_grant_route(&[&format!("echo \"STATUS {DATE}: x\" >> {other}")]);
}

#[test]
fn an_append_through_a_link_takes_the_grant_route() {
    let reads = Reads::new("wpk-status-link");
    let own = reads.own_handoff();
    std::os::unix::fs::symlink("w6-13.md", &own).expect("link the handoff");
    let append = format!("echo \"STATUS {DATE}: x\" >> {own}");
    reads.assert_grant_route(&[&append]);
    std::fs::remove_file(&own).expect("remove the link");
    std::fs::create_dir(&own).expect("create a directory");
    reads.assert_grant_route(&[&append]);
    std::fs::remove_dir(&own).expect("remove the directory");
    let verdict = reads.ask_as(&reads.repo, "Monitor", json!({"command": append}));
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn an_append_that_asks_to_leave_the_sandbox_takes_the_grant_route() {
    let reads = Reads::new("wpk-status-unsandboxed");
    let command = format!("echo \"STATUS {DATE}: x\" >> {}", reads.own_handoff());
    let input = json!({"command": command, "dangerouslyDisableSandbox": true});
    let verdict = reads.ask_as(&reads.repo, "Bash", input);
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_file_tool_grant_survives_an_unrelated_file_rewritten_after_the_request() {
    let reads = Reads::new("wpk-edit-grant");
    write(&reads.repo.join("other.sh"), "echo one\n");
    let file = reads.repo.join("src/a.rs");
    let input = json!({"file_path": file, "old_string": "a", "new_string": "b"});
    let id = reads
        .ask_as(&reads.repo, "Edit", input.clone())
        .id()
        .to_owned();
    reads.lead.grant("allow", &id);
    write(&reads.repo.join("other.sh"), "echo two, and longer\n");
    let retry = reads.ask_as(&reads.repo, "Edit", input);
    assert_eq!(retry.behavior, "allow", "{}", retry.message);
}
