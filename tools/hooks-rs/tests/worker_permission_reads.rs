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
        "git ls-tree HEAD",
        "git ls-files",
        "git show HEAD",
        "grep --count main src/a.rs",
        "grep --exclude-dir=target main src/a.rs",
        "grep --line-number --ignore-case main src/a.rs",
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
        "set -euo pipefail\ncd ./src && cat a.rs",
        "set -e; set -u; set -o pipefail; set +e; set -o errexit -o nounset; ls",
        "cd ./ && ls",
        "cd ./src; pwd",
        "cat -n src/a.rs",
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
        "jq -n '\"k\" | modulemeta'",
        "jq -n -L . '\"k\" | modulemeta'",
        "jq -nL . 1",
        "jq -n -L/tmp 1",
        "jq -n --library-path . 1",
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
        "uniq a -c",
        "uniq a -f 1",
        "cat --paging=always --pager=sh src/a.rs",
        "cat --number src/a.rs",
        "cat -P src/a.rs",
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
        // `pwd` names no file, so only the check of the `cd` target refuses this one.
        &outside.replace("&& ls", "&& pwd"),
        "cd / && ls",
        "cd ./.. && ls",
        "cd ./src/.. && ls",
        "cd ./away && ls",
        "cd ./missing && ls",
        "cd ./src/a.rs && ls",
        "cd && ls",
        "cd - && ls",
        "cd -P ./src && ls",
        "cd -P && ls",
        "cd +1 && ls",
        "cd ./src . && ls",
        "cd ./src && cd src",
    ]);
}

// A mention of `gh` after a `cd` into the worktree is judged as the same call without the `cd`,
// when neither holds a git command.
#[test]
fn a_gh_mention_after_a_cd_into_the_worktree_is_no_gh_call() {
    let reads = Reads::new("wpk-cd-mention");
    reads.assert_allowed(&[r#"cd ./src && grep -n "gh api" a.rs"#]);
    reads.assert_users_own(&[
        r#"cd /tmp && grep -rn "gh api" ."#,
        r#"cd ./away && grep -n "gh api" b.rs"#,
        r#"cd ./src && git log --grep "gh api""#,
        r#"cd ./src && grep -n "gh api" a.rs > out"#,
        r#"cd ./src && grep -rn "gh api" . && gh api -X POST repos/o/r/merges"#,
    ]);
    reads.assert_grant_route(&[r#"cd ./src && grep -rn "gh api" ."#]);
}

#[test]
fn a_read_that_searches_for_files_takes_the_grant_route() {
    Reads::new("wpk-search").assert_grant_route(&[
        "grep -r main src/a.rs",
        "grep -rn main src",
        "grep -nr main",
        "grep --recursive main",
        "grep --recursive=x main",
        "egrep -r main",
        "grep -3 main",
        "grep -n --include='*/*' main",
        "grep -n --include '*/a.rs' main src/a.rs",
        "grep -n --include=a.rs main src/a.rs",
        "grep main src",
        "cd ./src && grep main .",
        "git grep --untracked main",
        "git --no-pager grep --untr main",
        "git grep --no-index main",
        "git diff --no-index src src",
    ]);
}

#[test]
fn a_grep_of_named_files_or_of_its_input_is_allowed() {
    Reads::new("wpk-search-named").assert_allowed(&[
        "grep -n main src/a.rs",
        "grep -A3 -m1 main src/a.rs",
        "cat src/a.rs | grep -c main",
        "git grep -n main",
        "git diff --unified=1",
    ]);
}

// rustfmt follows a checked file's `mod` declarations, and a `#[path]` can name any file.
#[test]
fn rustfmt_check_takes_the_grant_route() {
    Reads::new("wpk-rustfmt").assert_grant_route(&[
        "rustfmt --check src/a.rs",
        "rustfmt --edition 2021 --check src/a.rs",
        "cd ./src && rustfmt --check a.rs",
    ]);
}

#[test]
fn a_read_of_a_file_with_a_second_hard_link_takes_the_grant_route() {
    let reads = Reads::new("wpk-hard-link");
    let secret = reads.lead.tmp.path().join("outside/b.rs");
    std::fs::hard_link(&secret, reads.repo.join("src/x")).expect("link inside");
    let own = reads.own_handoff();
    std::fs::hard_link(&secret, &own).expect("link the handoff");
    reads.assert_grant_route(&[
        "cat src/x",
        "cd ./src && head -1 x",
        "grep -n main src/a.rs src/x",
        "git diff --no-index src/x src/a.rs",
        &format!("cat {own}"),
    ]);
}

#[test]
fn a_git_read_of_another_repository_takes_the_grant_route() {
    let reads = Reads::new("wpk-git-other");
    git(&reads.repo, &["init", "-q", "nested"]);
    let nested = reads.repo.join("nested");
    git(&nested, &["config", "core.fsmonitor", "./run.sh"]);
    reads.assert_grant_route(&[
        "cd ./nested && git status",
        "ls; cd ./nested; git diff | wc -l",
    ]);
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
    for command in ["git status", "cd ./src && git log --oneline -1"] {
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
    reads.assert_grant_route(&["git status", "cd ./src && git diff"]);
}

#[test]
fn a_git_read_of_a_tracked_file_behind_a_linked_directory_takes_the_grant_route() {
    let reads = Reads::new("wpk-git-linked-dir");
    write(&reads.repo.join("kept/b.rs"), "fn main() {}\n");
    git(&reads.repo, &["add", "kept/b.rs", "src/a.rs"]);
    std::fs::remove_dir_all(reads.repo.join("kept")).expect("remove the directory");
    reads.assert_allowed(&["git status", "cd ./src && git grep -h -e ''"]);
    std::os::unix::fs::symlink("src", reads.repo.join("kept")).expect("link inside");
    reads.assert_allowed(&["git status"]);
    std::fs::remove_file(reads.repo.join("kept")).expect("remove the link");
    std::os::unix::fs::symlink("../outside", reads.repo.join("kept")).expect("link outside");
    reads.assert_grant_route(&["git grep -h -e ''", "cd ./src && git diff"]);
}

#[test]
fn a_git_read_once_the_worktrees_git_file_is_moved_aside_takes_the_grant_route() {
    let mut reads = Reads::new("wpk-git-file-gone");
    let tree = reads.repo.join(".worktrees/t");
    let path = tree.display().to_string();
    git(&reads.repo, &["worktree", "add", "-q", "--detach", &path]);
    let main = std::mem::replace(&mut reads.repo, tree.clone());
    let ask = |command: &str| {
        let input = json!({"command": command});
        let payload = json!({"cwd": tree, "tool_name": "Bash", "tool_input": input});
        let mut hook = reads.lead.hook(WORKER);
        hook.env("CLAUDE_PROJECT_DIR", &tree)
            .env("AGENT_GIT_COMMON_DIR", main.join(".git"));
        verdict(&run(&mut hook, &payload.to_string()))
    };
    let verdict = ask("git ls-files");
    assert_eq!(verdict.behavior, "allow", "{}", verdict.message);
    std::fs::rename(tree.join(".git"), tree.join("moved")).expect("move the file aside");
    let verdict = ask("git grep -h -e main -- :/");
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[cfg(target_os = "linux")]
#[test]
fn a_path_through_the_process_directory_takes_the_grant_route() {
    let reads = Reads::new("wpk-proc");
    std::os::unix::fs::symlink("/proc/self/cwd", reads.repo.join("here")).expect("link to /proc");
    reads.assert_grant_route(&[
        "cat /proc/self/cwd/src/a.rs",
        "cat here/src/a.rs",
        "cd ./here && ls",
    ]);
}

#[test]
fn a_path_through_the_device_directory_takes_the_grant_route() {
    let reads = Reads::new("wpk-dev");
    let top = reads.repo.canonicalize().expect("resolve the repository");
    let round = format!("/dev/..{}", top.display());
    std::os::unix::fs::symlink(round, reads.repo.join("round")).expect("link round");
    std::os::unix::fs::symlink("src", reads.repo.join("near")).expect("link inside");
    reads.assert_allowed(&["cat near/a.rs", "cd ./near && ls"]);
    reads.assert_grant_route(&["cat round/src/a.rs", "cd ./round && ls"]);
}

#[test]
fn a_git_path_that_leaves_the_checkout_from_its_top_takes_the_grant_route() {
    let reads = Reads::new("wpk-git-top");
    let src = reads.repo.join("src");
    for command in [
        "git blame --contents ../a.json a.rs",
        "git blame --ignore-revs-file ../a.json a.rs",
    ] {
        let verdict = reads.ask_as(&src, "Bash", json!({"command": command}));
        assert!(!verdict.id().is_empty(), "{command}: {}", verdict.message);
    }
}

#[test]
fn a_cat_file_that_takes_object_names_from_its_input_takes_the_grant_route() {
    let reads = Reads::new("wpk-cat-file");
    reads.assert_allowed(&["git cat-file -p HEAD"]);
    reads.assert_grant_route(&[
        "git cat-file --batch",
        "git cat-file --batch-check",
        "git cat-file --batch-command",
        "git cat-file --batch-all-objects --batch",
        "echo HEAD | git cat-file --bat",
        "git cat-file --unpacked",
    ]);
}

#[test]
fn a_cd_the_shell_may_skip_that_would_enter_a_link_out_takes_the_grant_route() {
    let reads = Reads::new("wpk-cd-skipped-link");
    std::fs::create_dir_all(reads.repo.join("src/x")).expect("create the directory");
    std::os::unix::fs::symlink("../outside", reads.repo.join("x")).expect("link outside");
    reads.assert_grant_route(&[
        "test -d nothing && cd ./src; cd ./x; ls",
        "true || cd ./src && cd ./x; ls",
    ]);
}

#[test]
fn a_single_quoted_string_followed_by_a_quote_takes_the_grant_route() {
    let reads = Reads::new("wpk-rc-quotes");
    std::fs::create_dir_all(reads.repo.join("src")).expect("create the directory");
    std::fs::write(reads.repo.join("src/a.rs"), "x\n").expect("write the file");
    reads.assert_grant_route(&["cat 'src/a''.rs'", "cd './sr''c' && ls", "echo 'a''b'"]);
    reads.assert_grant_route(&["echo ''''", "cat 'src/a.rs'''"]);
}

#[test]
fn single_quoted_strings_that_a_shell_reads_one_way_are_allowed() {
    let reads = Reads::new("wpk-quotes-plain");
    std::fs::create_dir_all(reads.repo.join("src")).expect("create the directory");
    std::fs::write(reads.repo.join("src/a.rs"), "x\n").expect("write the file");
    reads.assert_allowed(&["cat 'src/a.rs'", "cat 'src/a.rs' 'src/a.rs'", "echo ''"]);
}

#[test]
fn a_file_tool_run_from_the_claude_directory_is_judged_by_its_path() {
    let reads = Reads::new("wpk-claude-cwd");
    let cwd = reads.repo.join(".claude");
    std::fs::create_dir_all(&cwd).expect("create .claude");
    let edit = |path: PathBuf| reads.ask_as(&cwd, "Edit", json!({"file_path": path}));
    let other = edit(reads.repo.join("src/a.rs"));
    assert!(!other.id().is_empty(), "{}", other.message);
    let settings = edit(cwd.join("settings.json"));
    assert!(
        settings.message.contains("a file tool aimed at"),
        "{}",
        settings.message
    );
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
    reads.assert_grant_route(&["true || cd ./src && cd ./nested; git status"]);
}

#[test]
fn a_read_that_names_the_settings_or_the_claude_directory_takes_the_grant_route() {
    Reads::new("wpk-settings").assert_grant_route(&[
        "cat .claude/settings.json",
        "grep -n ask .claude/settings.local.json | sort",
        "git status .claude/settings.json",
        "ls .claude",
        "cd ./ && wc -l .claude/settings.json",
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
    let verdict = Reads::new("wpk-writer").ask("cd ./src && cp a .claude/settings.json");
    assert!(
        verdict.message.contains("segment: cp a"),
        "{}",
        verdict.message
    );
}

#[test]
fn a_settings_refusal_of_a_shape_no_known_read_takes_names_the_shape() {
    let reads = Reads::new("wpk-shape");
    for command in [
        "git show HEAD^:.claude/settings.json",
        "cd src && cat .claude/settings.json",
    ] {
        reads.assert_users_own(&[command]);
        let verdict = reads.ask(command);
        assert!(
            verdict
                .message
                .contains("in a shape no known read takes (a ^,"),
            "{command}: {}",
            verdict.message
        );
    }
}

#[test]
fn a_cd_to_a_target_a_shell_could_search_for_takes_the_grant_route() {
    let reads = Reads::new("wpk-cd-searched");
    std::fs::create_dir(reads.repo.join(".hidden")).expect("create the directory");
    reads.assert_grant_route(&[
        "cd src && ls",
        "cd src/ && pwd",
        "cd . && ls",
        "cd .hidden && ls",
    ]);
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
        "cd ./src && cat -l",
        "cd ./src | cat -l",
        "cd ./src | cat link.rs",
        "ls /tmp",
        "grep k away/b.rs",
        "jq -n --rawfile k ../outside/b.rs 1",
        "git diff --no-index ../outside/b.rs src/a.rs",
        "git blame --contents=../outside/b.rs src/a.rs",
        "diff src src",
        "diff src/a.rs src",
        "test -f ../outside/b.rs",
        "sort ../outside/b.rs",
    ]);
    for command in ["ls", "grep k", "cat b.rs"] {
        let input = json!({"command": command});
        let verdict = reads.ask_as(&reads.lead.tmp.path().join("outside"), "Bash", input);
        assert!(!verdict.id().is_empty(), "{command}: {}", verdict.message);
    }
}

/// Hold a worker whose main checkout sets `WORKER_READ_ROOTS`, with HOME at `home/` beside the
/// worktree and `outside/`.
struct Rooted(Reads);

impl Rooted {
    /// `value` is given the real path of the directory that holds them all.
    fn new(test: &str, value: impl Fn(&str) -> String) -> Rooted {
        let reads = Reads::new(test);
        let tmp = reads.lead.tmp.path().canonicalize().expect("real tmp");
        let value = value(&tmp.display().to_string());
        let line = format!("WORKER_READ_ROOTS=\"{value}\"\n");
        write(&reads.repo.join(".claude/project.env"), &line);
        Rooted(reads)
    }

    /// Ask about `command`, with `{tmp}` standing for the directory that holds them all.
    fn ask(&self, command: &str) -> Verdict {
        self.ask_env(command, &[])
    }

    fn ask_env(&self, command: &str, envs: &[(&str, &str)]) -> Verdict {
        let tmp = self.0.lead.tmp.path();
        let real = |text: &str| text.replace("{tmp}", &tmp.display().to_string());
        let input = json!({"command": real(command)});
        let payload = json!({"cwd": self.0.repo, "tool_name": "Bash", "tool_input": input});
        let mut hook = self.0.lead.hook(WORKER);
        // In the repository, where a relative root would name a directory beside it.
        hook.current_dir(&self.0.repo)
            .env("CLAUDE_PROJECT_DIR", &self.0.repo)
            .env("AGENT_GIT_COMMON_DIR", self.0.repo.join(".git"))
            .env("HOME", tmp.join("home"))
            .envs(envs.iter().map(|(name, value)| (name, real(value))));
        verdict(&run(&mut hook, &payload.to_string()))
    }

    fn write(&self, path: &str) {
        write(&self.0.lead.tmp.path().join(path), "k\n");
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
        assert_eq!(self.0.lead.requests(), 0);
    }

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
}

#[test]
fn another_projects_private_folder_takes_the_grant_route() {
    let rooted = Rooted::new("wpk-roots-other-private", |_| "~/".into());
    rooted.write("home/notes");
    rooted.write("home/.agent-work/elsewhere/private/names");
    rooted.assert_allowed(&["cat {tmp}/home/notes"]);
    rooted.assert_grant_route(&["cat {tmp}/home/.agent-work/elsewhere/private/names"]);
}

#[test]
fn a_read_of_a_file_in_a_read_root_is_allowed() {
    let rooted = Rooted::new("wpk-roots", |tmp| format!("{tmp}/outside ~/shared"));
    rooted.write("home/shared/c.rs");
    rooted.assert_allowed(&[
        "cat {tmp}/outside/b.rs",
        "cat ../outside/b.rs",
        "cat away/b.rs",
        "grep -n main {tmp}/outside/b.rs src/a.rs",
        "head -1 {tmp}/home/shared/c.rs | wc -c",
        "ls {tmp}/outside",
        "ls -lr --reverse {tmp}/outside",
        "ls -- {tmp}/outside",
        // Only an `ls` has its options judged: another program may carry a -R or -L.
        "grep -L k {tmp}/outside/b.rs",
        "ls -RL src",
        "diff src/a.rs {tmp}/outside/b.rs",
    ]);
}

#[test]
fn a_read_beside_or_out_of_a_read_root_takes_the_grant_route() {
    let rooted = Rooted::new("wpk-roots-out", |tmp| format!("{tmp}/outside"));
    rooted.write("outside-2/b.rs");
    rooted.write("elsewhere/x");
    rooted.write("outside/two");
    let tmp = rooted.0.lead.tmp.path();
    std::os::unix::fs::symlink("../elsewhere/x", tmp.join("outside/out")).expect("link out");
    std::fs::hard_link(tmp.join("outside/two"), tmp.join("outside/one")).expect("hard link");
    rooted.assert_grant_route(&[
        "cat {tmp}/outside-2/b.rs",
        "cat {tmp}/elsewhere/x",
        "cat {tmp}/outside/out",
        "cat {tmp}/outside/../elsewhere/x",
        "cat {tmp}/outside/one",
        // What appears there later can be a name the hook refuses.
        "cat {tmp}/outside/missing.rs",
        "tail -F {tmp}/outside/.env",
        // These list names that no word gives, hidden ones and those behind a link.
        "ls -R {tmp}/outside",
        "ls -laL {tmp}/outside",
        "ls --recurs {tmp}/outside",
        "ls --dereference away",
        // An alias of eza or lsd walks with these.
        "ls --tree {tmp}/outside",
        "ls -T {tmp}/outside",
        "ls --level=2 {tmp}/outside",
        "diff {tmp}/outside {tmp}/outside",
        "grep -r k {tmp}/outside",
        "cd {tmp}/outside && cat b.rs",
        "git diff {tmp}/outside/b.rs src/a.rs",
        "git diff --no-index {tmp}/outside/b.rs src/a.rs",
        "rm {tmp}/outside/b.rs",
    ]);
}

#[test]
fn a_name_the_sandbox_hides_in_a_read_root_takes_the_grant_route() {
    let rooted = Rooted::new("wpk-roots-hidden", |tmp| format!("{tmp}/outside"));
    let names = [
        "outside/.env",
        "outside/deep/.ENV.local",
        "outside/credentials.json",
        "outside/deep/Credentials/key",
        "outside/deep/secrets.prod.env",
    ];
    names.iter().for_each(|name| rooted.write(name));
    let tmp = rooted.0.lead.tmp.path();
    std::os::unix::fs::symlink(".env", tmp.join("outside/plain")).expect("link to it");
    for name in names.iter().chain(&["outside/plain"]) {
        rooted.assert_grant_route(&[&format!("cat {{tmp}}/{name}")]);
    }
}

#[test]
fn a_credential_store_under_a_read_root_takes_the_grant_route() {
    let rooted = Rooted::new("wpk-roots-stores", |_| "~/".into());
    rooted.write("home/notes");
    rooted.write("home/.ssh/id_ed25519");
    rooted.write("home/.docker/config.json");
    rooted.assert_allowed(&["cat {tmp}/home/notes"]);
    rooted.assert_grant_route(&[
        "cat {tmp}/home/.ssh/id_ed25519",
        "cat {tmp}/home/.docker/config.json",
    ]);
    // Another directory where the filesystem tells case apart, the store itself where not.
    rooted.write("home/.SSH/id_ed25519");
    rooted.assert_grant_route(&["cat {tmp}/home/.SSH/id_ed25519"]);
}

#[test]
fn the_mcp_config_file_under_a_read_root_takes_the_grant_route() {
    let rooted = Rooted::new("wpk-roots-mcp", |_| "~/".into());
    rooted.write("home/notes");
    rooted.write("home/tokens.json");
    let link = rooted.0.lead.tmp.path().join("home/mcp.json");
    std::os::unix::fs::symlink("tokens.json", link).expect("link the config");
    // From the main checkout, as the launch reads it.
    let file = [("WORKER_MCP_CONFIG", "../home/mcp.json")];
    let ask = |command| rooted.ask_env(command, &file);
    assert_eq!(ask("cat {tmp}/home/notes").behavior, "allow");
    for command in ["cat {tmp}/home/mcp.json", "cat {tmp}/home/tokens.json"] {
        assert!(!ask(command).id().is_empty(), "{command}");
    }
    // With no main checkout to name it from, no root opens.
    let lost = [("AGENT_GIT_COMMON_DIR", "")];
    assert!(!rooted
        .ask_env("cat {tmp}/home/notes", &lost)
        .id()
        .is_empty());
}

#[test]
fn a_root_that_holds_the_launch_files_refuses_them_and_nothing_else() {
    let rooted = Rooted::new("wpk-roots-launch", |tmp| tmp.into());
    for name in [
        "other/notes",
        "other/mcp.json",
        "state/private/names",
        "state/launch/w.mcp.json",
    ] {
        rooted.write(name);
    }
    // `other/` is the main checkout, which holds no worktree of the worker's.
    let main = ("AGENT_GIT_COMMON_DIR", "{tmp}/other/.git");
    let ask = |command, key: &str| {
        let mcp = ("WORKER_MCP_CONFIG", key);
        rooted.ask_env(command, &[main, mcp])
    };
    // With no config file named, or inline JSON, the checkout itself is no store.
    for key in ["", r#"{"mcpServers":{}}"#] {
        assert_eq!(ask("cat {tmp}/other/notes", key).behavior, "allow", "{key}");
        assert_eq!(
            ask("cat {tmp}/other/mcp.json", key).behavior,
            "allow",
            "{key}"
        );
    }
    // The config file, named from the main checkout, and what the launch keeps in the state.
    assert_eq!(ask("cat {tmp}/other/notes", "mcp.json").behavior, "allow");
    for command in [
        "cat {tmp}/other/mcp.json",
        "cat {tmp}/state/private/names",
        "cat {tmp}/state/launch/w.mcp.json",
        "ls {tmp}/state/launch",
    ] {
        assert!(!ask(command, "mcp.json").id().is_empty(), "{command}");
    }
}

#[test]
fn a_store_the_environment_moves_into_a_read_root_takes_the_grant_route() {
    let rooted = Rooted::new("wpk-roots-moved", |_| "~/".into());
    rooted.write("home/notes");
    rooted.write("home/gpg/key");
    let moved = [("GNUPGHOME", "{tmp}/home/gpg")];
    let ask = |command, envs: &[_]| rooted.ask_env(command, envs);
    assert_eq!(ask("cat {tmp}/home/notes", &moved).behavior, "allow");
    assert!(!ask("cat {tmp}/home/gpg/key", &moved).id().is_empty());
    // A relative one cannot be listed, so no root opens.
    let unlisted = [("GNUPGHOME", "gpg")];
    assert!(!ask("cat {tmp}/home/notes", &unlisted).id().is_empty());
}

#[test]
fn a_path_the_project_reopens_to_the_sandbox_takes_the_grant_route() {
    let rooted = Rooted::new("wpk-roots-reopened", |_| "~/".into());
    rooted.write("home/notes");
    rooted.write("home/.vault-token");
    let reopen = |reopened: &str| {
        let env = rooted.0.repo.join(".claude/project.env");
        let lines = format!("WORKER_READ_ROOTS=\"~/\"\nWORKER_ALLOWED_READS=\"{reopened}\"\n");
        write(&env, &lines);
    };
    reopen("~/.vault-token");
    rooted.assert_allowed(&["cat {tmp}/home/notes"]);
    rooted.assert_grant_route(&["cat {tmp}/home/.vault-token"]);
    // Neither names a path to refuse, so no root opens.
    for reopened in ["~/.vault-*", "secrets/token"] {
        reopen(reopened);
        rooted.assert_grant_route(&["cat {tmp}/home/notes"]);
    }
}

#[test]
fn an_unset_relative_or_missing_read_root_opens_nothing() {
    for (test, value) in [
        ("wpk-roots-unset", ""),
        ("wpk-roots-relative", "../outside outside"),
        ("wpk-roots-missing", "/nowhere-to-be-found ~"),
    ] {
        Rooted::new(test, |_| value.into()).assert_grant_route(&["cat {tmp}/outside/b.rs"]);
    }
}

#[test]
fn an_option_that_opens_an_unnamed_file_takes_the_grant_route() {
    Reads::new("wpk-unnamed-file").assert_grant_route(&[
        "grep -f src/a.rs src/a.rs",
        "grep -nfx src/a.rs",
        "grep -R k .",
        "grep -nS k src/a.rs",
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
        "cd ./src && cat a.rs",
        "cat src/../src/a.rs",
        "grep -n -A2 -e main --exclude=b.rs --color=never src/a.rs",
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
        &format!("grep x {handoffs}"),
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
fn an_append_to_a_handoff_with_a_second_hard_link_takes_the_grant_route() {
    let reads = Reads::new("wpk-status-hard-link");
    let own = reads.own_handoff();
    let other = reads.lead.tmp.path().join("outside/b.rs");
    std::fs::hard_link(other, &own).expect("link the handoff");
    reads.assert_grant_route(&[&format!("echo \"STATUS {DATE}: x\" >> {own}")]);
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
