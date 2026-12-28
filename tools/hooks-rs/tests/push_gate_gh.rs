mod common;

use common::{expect_decision, git, hook, write, TempDir};
use std::os::unix::fs::symlink;

// No gh row reaches git, so none needs a repository.
const CWD: &str = "/w";

fn assert_asks(commands: &[&str]) {
    for command in commands {
        expect_decision(&mut hook("push-gate"), "ask", CWD, command, "can merge");
    }
}

fn assert_defers(commands: &[&str]) {
    for command in commands {
        expect_decision(&mut hook("push-gate"), "none", CWD, command, "");
    }
}

// The writes a GitHub App's setting turns into refusals: with none, each defers as before.
#[test]
fn defers_gh_writes_with_no_github_app() {
    let writes = [
        "gh issue create --title t --body b",
        "gh issue comment 5 --body b",
        "gh issue close 5",
        "gh pr create --fill",
        "gh pr comment 5 --body b",
        "gh pr edit 5 --body-file b.md",
        "gh api repos/o/r/issues/5/comments -f body=b",
    ];
    assert_defers(&writes);
    // In a repository too, where the empty setting is read.
    let (_dir, cwd) = repository("gate-no-app", "");
    assert_with_app(&cwd, "none", &writes);
}

/// A repository whose `project.env` sets `GITHUB_APP_ID` to `id`.
fn repository(test: &str, id: &str) -> (TempDir, String) {
    let dir = TempDir::new(test);
    git(dir.path(), &["init", "-q"]);
    write(
        &dir.path().join(".claude/project.env"),
        &format!("GITHUB_APP_ID=\"{id}\"\n"),
    );
    let cwd = dir.path().to_str().expect("a UTF-8 path").to_owned();
    (dir, cwd)
}

/// A repository whose `project.env` sets a GitHub App.
fn with_app(test: &str) -> (TempDir, String) {
    repository(test, "123456")
}

fn assert_with_app(cwd: &str, want: &str, commands: &[&str]) {
    let reason = if want == "deny" {
        "claude-hooks post"
    } else {
        ""
    };
    for command in commands {
        expect_decision(&mut hook("push-gate"), want, cwd, command, reason);
    }
}

#[test]
fn with_a_github_app_denies_a_write_under_the_users_login() {
    let (_dir, cwd) = with_app("gate-app-writes");
    assert_with_app(
        &cwd,
        "deny",
        &[
            "gh issue create --title t --body b",
            "gh issue new --title t",
            "gh issue comment 5 --body b",
            "gh issue edit 5 --title x",
            "gh issue close 5",
            "gh pr create --draft --base main --title t --body-file b.md",
            "gh pr comment 5 --body b",
            "gh pr edit 5 --body-file b.md",
            "gh pr review 5 --comment -b x",
            "gh pr review 5 --approve",
            // Option forms, quoting and expansions.
            "gh -R o/r issue comment 5 --body b",
            "gh pr --repo=o/r comment 5 -b x",
            r#"gh "issue" 'comment' 5"#,
            r"g\h issue comment 5",
            "gh issue com''ment 5",
            "gh issue $v 5",
            // Chains and prefixes.
            "cd x && gh issue comment 5 --body b",
            "gh issue list; gh issue close 5",
            "GH_REPO=o/r gh issue comment 5 --body b",
            "x=$(gh pr create --fill)",
            "echo y | gh pr comment 5 --body-file -",
            // The paid review's words are the whole body, or the comment is the agent's own.
            r#"gh pr comment 5 --body "@claude review please""#,
            r#"gh pr comment 5 --body "@claude review" --edit-last"#,
            // The same writes through the API.
            "gh api repos/o/r/issues -f title=t",
            "gh api repos/{owner}/{repo}/issues/5/comments -f body=b",
            "gh api -X PATCH repos/o/r/issues/comments/1 -f body=b",
            "gh api -XDELETE repos/o/r/issues/comments/1",
            "gh api --method=PATCH repos/o/r/pulls/5 -f title=t",
            "gh api repos/o/r/pulls/5/reviews -f event=COMMENT",
            "gh api repos/o/r/pulls/5/comments/1/replies -f body=b",
            r#"gh api graphql -f query='mutation{addComment(input:{subjectId:"x",body:"y"}){clientMutationId}}'"#,
            r#"gh api graphql -f query='mutation{addPullRequestReviewThreadReply(input:{pullRequestReviewThreadId:"x",body:"y"}){clientMutationId}}'"#,
            r#"gh api graphql -f query='mutation { createIssue (input:{repositoryId:"x",title:"y"}){clientMutationId}}'"#,
            "gh issue reopen 5 --comment x",
            "gh pr new --fill",
            "gh pr $v 5",
            "gh pr close 5 -c x",
            "gh pr reopen 5 -c x",
            // A write after a call the gate would only ask about.
            "gh pr merge 5; gh issue comment 5 --body b",
            // Each way `gh api` comes to send.
            "gh api repos/o/r/issues --input body.json",
            "gh api repos/o/r/issues --field title=t",
            "gh api repos/o/r/issues --raw-field title=t",
            "gh api repos/o/r/issues -F title=t",
            "gh api --method DELETE repos/o/r/issues/comments/1",
            "gh api https://api.github.com/repos/o/r/issues -f title=t",
            "gh api -X PATCH repos/o/r/comments/1 -f body=b",
            // A commit's comment, and a repository one variable names.
            "gh api repos/o/r/commits/abc/comments -f body=b",
            "gh api \"repos/$REPO/issues/5/comments\" -f body=b",
            "gh api -H 'a: b' repos/o/r/issues?x=/merge -f title=t",
        ],
    );
    for name in [
        "updateIssue",
        "closeIssue",
        "reopenIssue",
        "deleteIssue",
        "createPullRequest",
        "updatePullRequest",
        "closePullRequest",
        "reopenPullRequest",
        "submitPullRequestReview",
        "dismissPullRequestReview",
        "updateIssueComment",
        "deleteIssueComment",
        "addPullRequestReview",
        "addPullRequestReviewComment",
        "addPullRequestReviewThread",
        "updatePullRequestReview",
        "updatePullRequestReviewComment",
    ] {
        let command =
            format!("gh api graphql -f query='mutation{{{name}(input:{{}}){{clientMutationId}}}}'");
        assert_with_app(&cwd, "deny", &[&command]);
    }
}

#[test]
fn with_a_github_app_leaves_the_other_calls_as_they_were() {
    let (_dir, cwd) = with_app("gate-app-reads");
    assert_with_app(
        &cwd,
        "none",
        &[
            r#"gh pr comment 5 --body "@claude review""#,
            "gh pr comment 5 -b '@claude review full'",
            r#"gh pr comment -R o/r 5 --body="@claude review""#,
            "gh pr ready 5",
            "gh pr view 5",
            "gh issue list",
            "gh issue view 5 --comments",
            "gh api repos/o/r/issues/5/comments --paginate",
            "gh api -X GET repos/o/r/issues -f state=open",
            "gh api search/issues -f q=label:x",
            r#"gh api graphql -f query='mutation{resolveReviewThread(input:{threadId:"x"}){thread{isResolved}}}'"#,
            r#"gh api graphql -f query='query{repository(owner:"o",name:"r"){issues(first:1){totalCount}}}'"#,
            "echo gh issue comment 5",
            r#"git commit -m "gh pr create""#,
        ],
    );
    assert_with_app(
        &cwd,
        "ask",
        &[
            "gh pr merge 5",
            "gh api -X PUT repos/o/r/pulls/5/merge",
            "bash -c 'gh issue comment 5'",
            // A branch or a file write, and not a post.
            "gh api -X PUT repos/o/r/pulls/5/update-branch",
            r#"gh api graphql -f query='mutation{updatePullRequestBranch(input:{pullRequestId:"x"}){clientMutationId}}'"#,
            "gh api -X PUT repos/o/r/contents/docs/issues/x.md -f message=m",
        ],
    );
}

#[test]
fn with_a_github_app_leaves_a_mention_after_a_cd() {
    let (dir, cwd) = with_app("gate-app-cd");
    std::fs::create_dir(dir.path().join("x")).expect("make a directory");
    write(&dir.path().join("notes"), "");
    expect_decision(
        hook("push-gate").env("CLAUDE_PROJECT_DIR", &cwd),
        "none",
        &cwd,
        "cd ./x && grep 'gh pr comment' ../notes",
        "",
    );
}

#[test]
fn with_a_github_app_denies_a_write_behind_what_hides_it() {
    let (_dir, cwd) = with_app("gate-app-after");
    assert_with_app(
        &cwd,
        "deny",
        &[
            "cat <<EOF\nit's text\nEOF\ngh issue comment 5 --body b",
            "cat <<-'END' >notes\n\ttext\n\tEND\ngh pr create --fill",
            "# the user's answer\ngh issue comment 5 --body b",
            "echo a\n  # note\ngh issue close 5",
            // A quoted `<<` opens no heredoc, a `<<<` is none, and a delimiter may be escaped.
            "echo \"<<EOF\"\ngh issue comment 5 --body b\nEOF",
            "# note\njq . <<<x\ngh issue comment 5 --body b",
            "cat <<\\EOF\nit's\nEOF\ngh issue comment 5 --body b",
            // A `"$(…)"` or a trailing comment before the write hides nothing.
            "git commit -m \"$(cat <<'EOF'\nit's (a) message\nEOF\n)\" && gh pr create --fill",
            "B=\"$(cat \"$F\")\"; gh pr comment 5 --body \"$B\"",
            "ls # note\ngh issue comment 5 --body b",
            "# note\necho \"issue #5\" && gh issue comment 5 --body b",
            "cat <<EOF\nit's\nEOF\necho 'issue #5' && gh issue comment 5 --body b",
            "# note\necho \\\" \"issue #5\" && gh issue comment 5 --body b",
            // Text around a substitution, two levels of parentheses, `$'…'`, and a write inside.
            "B=\"Fixed in $(git rev-parse HEAD)\"; gh pr comment 5 --body \"$B\"",
            "git push origin \"HEAD:$(git branch --show-current)\" && gh pr create --fill",
            "B=\"$(echo $(date (x)))\"; gh issue comment 5 --body \"$B\"",
            "echo $'it\\'s' \"$(date)\"; gh issue comment 5 --body b",
            "cat > b.md <<'EOF'\ntext\nEOF\nURL=\"$(gh pr create --title t --body-file b.md)\"",
            "url=\"$(gh pr create --fill)\"",
            // A substitution leaves the path or the subcommand around it readable.
            "cat > b.md <<'EOF'\ntext\nEOF\ngh api \"repos/o/r/issues/$(cat n)/comments\" -F body=@b.md",
            "# note\ngh issue $(echo comment) 5 --body b",
            // Parentheses inside one, a `case` pattern outside, and a `#` that opens no comment.
            "B=\"$( (date) && echo \"a #\")\"; gh issue comment 5 --body b",
            "# note\ncase x in a) :;; esac\ngh issue comment 5 --body b",
            "# note\necho a#b && gh issue comment 5 --body b",
            "# n\necho a\\ #b; gh issue comment 5 --body b",
            "ls;# it's\ngh issue comment 5 --body b",
            // Neither a backslash-newline that glues two words nor a word ending in `gh` after
            // an escape hides a write.
            "echo a\\\nb; gh issue comment 5 --body b",
            "# collect the findings\ngrep -n \"medium\\|high\" review.md\ngh issue comment 5 --body b",
            "B=\"$(grep \"medium\\|high\" review.md)\"; gh pr comment 5 --body \"$B\"",
            "B=\"$(printf 'Severity:\\nhigh')\"; gh pr comment 5 --body \"$B\"",
            "N=\"$(grep -c '\\bgh\\b' README.md)\"; gh issue comment 5 --body \"$N\"",
            // A comment on a later line, the quoting inside the pass, and two substitutions.
            "echo a\n# the user's answer\ngh issue comment 5 --body b",
            "# note\necho \"a \\\" #b\"; gh issue comment 5 --body b",
            "# note\necho \"costs $'\"; gh issue comment 5 --body b",
            "B=\"the user's $(date)\"; gh pr comment 5 --body \"$B\"",
            "# note\necho $'a'#b; gh issue comment 5 --body b",
            "# note\nx=\"$(gh pr create --fill) $(date)\"",
        ],
    );
    // Inside the body or the comment it is text.
    assert_with_app(
        &cwd,
        "ask",
        &[
            "cat <<EOF\ngh pr merge 5\nEOF\ngh issue view 5",
            "cat <<EOF\ngh issue comment 5 --body b\nEOF",
            "cat <<'END-X'\ngh issue comment 5 --body b\nEND-X",
            "# gh issue comment 5 --body b\nls",
            "ls # gh issue comment 5 --body b",
            "N=\"$(grep -c '\\bgh\\b' README.md)\"",
            "git commit -m \"$(cat <<'EOF'\ngh issue comment 5\nEOF\n)\"",
        ],
    );
}

#[test]
fn the_app_setting_is_the_main_checkouts_file_alone() {
    let (dir, cwd) = with_app("gate-app-main");
    git(dir.path(), &["commit", "-q", "--allow-empty", "-m", "init"]);
    git(dir.path(), &["worktree", "add", "-q", "linked"]);
    let linked = dir.path().join("linked");
    write(&linked.join(".claude/project.env"), "GITHUB_APP_ID=\"\"\n");
    let linked = linked.to_str().expect("a UTF-8 path");
    for cwd in [cwd.as_str(), linked] {
        assert_with_app(cwd, "deny", &["gh issue comment 5 --body b"]);
    }
    let (_dir, cwd) = repository("gate-app-env", "");
    expect_decision(
        hook("push-gate").env("GITHUB_APP_ID", "123456"),
        "none",
        &cwd,
        "gh issue comment 5 --body b",
        "",
    );
}

#[test]
fn with_a_github_app_leaves_a_workers_writes_to_its_bot() {
    let (_dir, cwd) = with_app("gate-app-worker");
    expect_decision(
        hook("push-gate").env("AGENT_WORKER", "w-1"),
        "none",
        &cwd,
        "gh issue comment 5 --body b",
        "",
    );
}

#[test]
fn asks_for_gh_pr_merge_however_spelt() {
    assert_asks(&[
        "gh pr merge 5",
        "gh pr -R o/r merge 5",
        "gh pr --repo=o/r merge 5",
        "gh -R o/r pr merge 5",
        "/opt/homebrew/bin/gh pr merge 5",
        "env GH_REPO=o/r gh pr merge 5",
        "cd x && gh pr merge 5",
        "gh pr view 5; gh pr merge 5",
        "echo $(gh pr merge 5)",
        "x=`gh pr merge 5`",
        "(gh pr merge 5)",
        "bash -c 'gh pr merge 5'",
        "echo 5 | xargs gh pr merge",
        "echo pr merge 5 | xargs gh",
        r#"gh pr "merge" 5"#,
        "gh pr 'mer'ge 5",
        r"gh pr me\rge 5",
        "g''h pr merge 5",
        r"g\h pr merge 5",
        r#""gh" pr merge 5"#,
        "gh pr ${m} 5",
        "gh pr mer${x}ge 5",
        "gh pr $'merge' 5",
        "gh pr $(echo merge) 5",
        "gh pr {merge,5}",
        "gh {pr,merge} 5",
        "gh $cmd merge 5",
        "gh pr update-branch 5",
        "gh pr",
    ]);
}

#[test]
fn asks_for_gh_api_calls_that_merge_or_get_rewritten() {
    assert_asks(&[
        "gh api -X PUT repos/o/r/pulls/5/merge",
        "gh api repos/o/r/pulls/5/merge --method PUT",
        r#"gh api "repos/o/r/pulls/5/merge" -XPUT"#,
        "gh api -X PUT repos/o/r/pulls/5/me''rge",
        "gh api -X PUT repos/o/r/pulls/5/%6Derge",
        "gh api repos/o/r/merges -f base=main -f head=x",
        "gh api repos/o/r/merge-upstream -f branch=main",
        r#"gh api graphql -f query='mutation{mergePullRequest(input:{pullRequestId:"x"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{mergeBranch(input:{base:"main",head:"x"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{enablePullRequestAutoMerge(input:{pullRequestId:"x"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{enqueuePullRequest(input:{pullRequestId:"x"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{resolveReviewThread(input:{threadId:"x"}){thread{isResolved}} m:mergePullRequest(input:{pullRequestId:"y"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{resolveReviewThread(input:{threadId:"x"}){thread{isResolved}} m:'$'\x6d''ergePullRequest(input:{pullRequestId:"y"}){clientMutationId}}'"#,
        "gh api graphql --input q.json",
        "gh api graphql --input=q.json",
        "gh api graphql -F query=@q.graphql",
        "gh api graphql -F 'query=@q.graphql'",
        "gh api graphql -F query=@- <<'EOF'",
        r#"gh api graphql -f query="$(cat q.graphql)""#,
        "gh api graphql -f query=$q",
        "gh api -X PUT repos/o/r/pulls/5/${m}",
        "gh api -X PUT repos/o/r/pulls/5/$m",
        r#"gh api -X PUT "repos/o/r/pulls/5/$m""#,
        "gh api -X PUT repos/o/r/pulls/5/$'merge'",
        "gh api -X PUT repos/o/r/pulls/5/$(cat m)",
        "gh api -X PUT repos/o/r/pulls/5/`cat m`",
        "gh api -X PUT repos/o/r/pulls/5/{merge,}",
        "gh api -X PUT repos/o/r/pulls/5/m{e..e}rge",
        "gh api -X PUT repos/o/r/pulls/5/m*",
        r"gh api -X PUT repos/o/r/pulls/5/me\rge",
        "gh api >/dev/null -X PUT repos/o/r/pulls/5/$m",
        "gh api &>/dev/null -X PUT repos/o/r/pulls/5/$m",
        "gh api -X PUT >(cat) repos/o/r/pulls/5/$m",
        r#"gh api -f t="a | b" -X PUT repos/o/r/pulls/5/$m"#,
        "gh api -X PUT repos/o/r/pulls/5/$m # it's",
        r#"x="$(gh api -X PUT repos/o/r/pulls/5/$m)""#,
        "bash -c 'gh api -X PUT repos/o/r/pulls/5/$m'",
        r#"gh "api" -X PUT repos/o/r/pulls/5/$m"#,
    ]);
}

// Each of these moves a branch on origin with no push, so the push gate never sees it.
#[test]
fn asks_for_gh_api_calls_that_write_a_ref_or_a_file() {
    assert_asks(&[
        "gh api -X PATCH repos/o/r/git/refs/heads/main -f sha=abc -F force=true",
        "gh api repos/o/r/git/refs -f ref=refs/heads/x -f sha=abc",
        "gh api repos/o/r/git/refs --field sha=abc",
        "gh api repos/o/r/git/refs --raw-field sha=abc",
        "gh api repos/o/r/git/refs -F sha=abc",
        "gh api repos/o/r/git/refs -fsha=abc",
        "gh api -X POST repos/o/r/code-scanning/alerts/1/autofix/commits -f target_ref=refs/heads/x",
        "gh api --method DELETE repos/o/r/git/refs/heads/x",
        "gh api -XDELETE repos/o/r/git/refs/heads/x",
        "gh api -iXDELETE repos/o/r/git/refs/heads/x",
        "gh api --method=PUT repos/o/r/contents/README.md --field message=m",
        "gh api repos/o/r/contents/README.md -X PUT --raw-field message=m",
        r#"gh api "repos/o/r/contents/README.md" '-X' PUT"#,
        "gh api -X PUT repos/o/r/pulls/5/update-branch",
        "gh api repos/o/r/branches/x/rename -f new_name=main",
        r#"gh api graphql -f query='mutation{createRef(input:{name:"refs/heads/x"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{updateRef(input:{refId:"x",force:true}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{updateRefs(input:{repositoryId:"x"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{deleteRef(input:{refId:"x"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{createCommitOnBranch(input:{branch:{branchName:"main"}}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{updatePullRequestBranch(input:{pullRequestId:"x"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{createLinkedBranch(input:{issueId:"x",oid:"abc",name:"x"}){clientMutationId}}'"#,
        r#"gh api graphql -f query='mutation{revertPullRequest(input:{pullRequestId:"x"}){clientMutationId}}'"#,
    ]);
}

#[test]
fn asks_for_token_alias_extension_and_sync() {
    assert_asks(&[
        r#"curl -X PUT -H "Authorization: token $(gh auth token)" https://api.github.com/repos/o/r/pulls/5/merge"#,
        "gh auth token",
        "gh alias set m 'pr merge'",
        "gh m 5",
        "gh extension exec x",
        "gh auth status --show-token",
        "gh auth status -t",
        "gh repo sync o/r",
        r#"gh repo "sync" o/r"#,
        "GH pr merge 5",
    ]);
}

#[test]
fn asks_for_globs_and_placeholders_that_rewrite_a_call() {
    assert_asks(&[
        "gh pr view(:s/view/merge/) 5",
        "gh pr (merge) 5",
        "gh run(:s/run/pr/) merge 5",
        "gh api -X PUT repos/o/r/pulls/5/(merge)",
        "gh api -X PUT repos/o/r/pulls/5/@(merge)",
        r#"gh api -X PUT "repos/o/r/pulls/5/`cat m`""#,
        r#"gh api graphql -f query="`cat q.graphql`""#,
        "gh api -X PUT repos/o/r/pulls/5/m?rge",
        "gh api -X PUT repos/o/r/pulls/5/m[e]rge",
        "gh api -X PUT repos/o/r/pulls/5/Merge",
        "gh api -X PUT repos/{owner}/{repo}/pulls/5/{branch}",
        "gh api -X PUT repos/o/r/pulls/5/:branch",
        "GH_REPO=o/merge gh api -X PUT repos/o/r/pulls/5/{repo}",
    ]);
}

#[test]
fn asks_for_words_that_add_to_a_call_or_parse_it_again() {
    assert_asks(&[
        "echo repos/o/r/pulls/5/merge | xargs gh api -X PUT",
        "xargs gh api -X PUT <<< repos/o/r/pulls/5/merge",
        r"find . -exec gh api -X PUT {} \;",
        "parallel gh api -X PUT ::: repos/o/r/pulls/5/merge",
        "echo -t | xargs gh auth status",
        "gh auth status {-t,}",
        "gh auth status $'-t'",
        "gh auth status ${x:--t}",
        "gh auth status -?",
        "gh auth status x(:s/x/-t/)",
        "gh auth status 2>&1 -t",
        r#"gh auth status ";" -t"#,
        "gh auth status &>/dev/null -t",
        "gh repo $'sync' o/r",
        "gh repo {sync,} o/r",
        "gh repo `echo sync` o/r",
        "gh repo $(echo sync) o/r",
        "gh repo>/dev/null sync o/r",
        "gh repo sy`echo nc` o/r",
        "echo repos/o/r/pulls/5/merge | parallel gh api -X PUT",
        "echo merge | xargs -I view gh pr view 5",
        "echo sync | xargs -I view gh repo view",
        "echo pr | xargs -I issue gh issue merge 5",
        "echo merge | x''args -I@ gh api -X PUT repos/o/r/pulls/5/@",
        r"x\args gh api -X PUT <<< repos/o/r/pulls/5/merge",
        "x$''args gh api -X PUT <<< repos/o/r/pulls/5/merge",
        r#"par""allel gh api -X PUT repos/o/r/pulls/5/{} ::: merge"#,
        "zargs -- merge -- gh api -X PUT repos/o/r/pulls/5/",
        r"find merge '-exec' gh api -X PUT repos/o/r/pulls/5/{} \;",
        r#"find repos -type f -exec"" gh api -X PUT {} \;"#,
        "fd merge -x gh api -X PUT repos/o/r/pulls/5/{}",
        r"eval 'gh api -X PUT repos/o/r/pulls/5/'\$x",
        r"bash -c 'x=merge; gh api -X PUT repos/o/r/pulls/5/'\$x",
        r#"bash -c "x=merge; gh api -X PUT repos/o/r/pulls/5/\$x;""#,
        r"zsh -o pipefail -ic 'gh api -X PUT repos/o/r/pulls/5/'\?rge",
        "g$'h' pr merge 5",
        "gh api -X PUT repos/o/r/pulls/5/{owner}",
        "gh api -X PUT repos/o/r/pulls/5/:owner",
        "gh api -X PUT repos/o/r/pulls/5/:repo",
        "gh api repos/{owner}/{repo}-x/pulls/5",
        r#"echo repos/o/r/pulls/5/merge | "$u"xargs gh api -X PUT"#,
        "echo repos/o/r/pulls/5/merge | $u''xargs gh api -X PUT",
        r#""$u"parallel gh api -X PUT ::: repos/o/r/pulls/5/merge"#,
        r"$SHELL -c 'gh api -X PUT repos/o/r/pulls/5/'\$x",
        r"$SHELL -c 'true; gh api -X PUT repos/o/r/pulls/5/'\$x",
        r"bash <<< 'true; gh api -X PUT repos/o/r/pulls/5/'\$x",
        r"echo 'gh api -X PUT repos/o/r/pulls/5/'\$x | sh",
        r". <(echo 'true; gh api -X PUT repos/o/r/pulls/5/'\$x)",
        "env -S 'gh api -X PUT repos/o/r/pulls/5/${x}'",
        "echo merge | gxargs -I{} gh api -X PUT repos/o/r/pulls/5/{}",
        "fdfind merge -x gh api -X PUT repos/o/r/pulls/5/{}",
        "echo merge | x?rgs gh api -X PUT repos/o/r/pulls/5/",
        r"find . -execdir gh api -X PUT {} \;",
        r"find . -okdir gh api -X PUT {} \;",
        "echo merge | xargs -I view sh -c 'true; gh pr view 5'",
    ]);
}

#[test]
fn asks_for_calls_that_start_no_command() {
    assert_asks(&[
        r"echo x\; gh pr view 5",
        r#""$u"gh pr view 5"#,
        "x=1;xargs gh pr view 5",
        r"bash -c $'true \'\'; gh api -X PUT repos/o/r/pulls/5/\x6derge'",
        r"git -C . -c alias.m=$'!: \'\'; gh api -X PUT repos/o/r/pulls/5/\x6derge' m",
        r#"x=merge bash -c "$(echo "true; gh api -X PUT repos/o/r/pulls/5/\$x")""#,
        r#"eval "${u:-"true; gh api -X PUT repos/o/r/pulls/5/\$x"}""#,
        "echo merge | xargs -I view `` gh pr view 5",
        r"x=merge; eval `true` gh api -X PUT repos/o/r/pulls/5/\$x",
        "x=`: '`; bash -c 'true; gh pr view 5'",
        r#"x=`: "`; bash -c "true; gh pr view 5""#,
        "x=merge; eval ${u:-true; gh api -X PUT repos/o/r/pulls/5/'$x'}",
        r"x=merge; echo `gh api -X PUT repos/o/r/pulls/5/\$x; true`",
        r#"echo "$(bash -c $'$(gh api -X PUT repos/o/r/pulls/5/\x6derge)')""#,
        r#"eval "$(printf %b '$(gh api -X PUT repos/o/r/pulls/5/\x6derge)')""#,
        "x=`gh pr view 5 --json title`",
        "x=`true` gh pr view 5",
    ]);
}

#[test]
fn asks_when_a_comment_or_heredoc_hides_the_quoting() {
    assert_asks(&[
        "# it's\nx=merge bash -c 'true; gh api -X PUT repos/o/r/pulls/5/'\\$x",
        "true;# it's\nbash -c 'true; gh pr view 5'",
        "echo \\\\\n'x; gh pr view 5'",
        "true #x\\\ngh api -X PUT repos/o/r/pulls/5/merge",
        "true #x\\\ngh pr view 5",
        "echo a&# it's\nbash -c 'true; gh pr view 5'",
        "echo a|# it's\nbash -c 'true; gh pr view 5'",
        "(# it's\nbash -c 'true; gh pr view 5')",
        "echo a)# it's\nbash -c 'true; gh pr view 5'",
        "cat <# it's\nbash -c 'true; gh pr view 5'",
        "echo a ># it's\nbash -c 'true; gh pr view 5'",
        "sh <<EOF\ngh api -X PUT repos/o/r/pulls/5/\\$x\nEOF",
    ]);
}

// The "$( rewrite keeps what a heredoc, a comment or a quote before it hides, and a zsh `&!`
// starts a comment.
#[test]
fn asks_when_a_substitution_follows_hidden_text() {
    assert_asks(&[
        "eval \"$(sed s/view/merge/ <<'E'\n$(gh pr view 5)\nE\n)\"",
        "eval \"$(true #'\necho '$(gh pr view 5)' | sed s/view/merge/)\"",
        "true &!# it's\nx=merge bash -c 'true; gh api -X PUT repos/o/r/pulls/5/'\\$x",
    ]);
}

// A backslash-newline the shell keeps (a comment, a quote, a quoted heredoc delimiter) must
// not glue the next call.
#[test]
fn asks_when_a_kept_backslash_newline_precedes_a_call() {
    assert_asks(&[
        "bash -c '#x\\\ngh pr merge 5'",
        "eval '#x\\\ngh pr merge 5'",
        "bash -c $'#x\\\ngh pr merge 5'",
        "git -c alias.m='!#x\\\ngh pr merge 5' m",
        "true &!#x\\\ngh pr merge 5",
        "cat <<'x\\'\nx\\\ngh api -X PUT repos/o/r/pulls/5/merge",
    ]);
    for separator in [";", "&", "|", "(", ")", "<", ">"] {
        assert_asks(&[&format!("true{separator}#x\\\ngh pr view 5")]);
    }
}

#[test]
fn asks_when_an_escape_ends_in_a_letter_before_gh() {
    assert_asks(&[
        r"git -C . -c alias.m=$'!true\ngh pr merge 5' m",
        r"printf 'true\ngh api -X PUT repos/o/r/pulls/5/merge\n' | sh",
        r"bash -c $'x=1;\tgh pr merge 5'",
        r#"echo \ng"h" pr view 5"#,
        r"echo \nGH pr view 5",
    ]);
}

// A string holding one of these may not be plain text, so the `$(` in it starts no command.
#[test]
fn asks_when_the_string_before_a_substitution_is_not_plain() {
    for text in ["a$b", "a`", "a<", "a#", "a(", "a)"] {
        assert_asks(&[&format!("\"{text}$(gh pr view 5)\"")]);
    }
}

// An empty substitution or a `<->` glob ends no word in zsh, so a `(` qualifier after it
// rewrites the call.
#[test]
fn asks_for_a_zsh_qualifier_after_a_word_that_does_not_end() {
    assert_asks(&[
        "gh pr view``(:s/view/merge/) 5",
        "gh run``(:s/run/pr/) merge 5",
        "gh pr view<->(:s/view1/merge/) 5",
    ]);
}

#[test]
fn asks_for_a_call_split_across_lines_or_fed_to_a_shell() {
    assert_asks(&[
        "cat <<-EOF | sh\ngh pr view 5\nEOF",
        "gh pr \\\nmerge 5",
        "g\\\nh pr merge 5",
        "gh api -X PUT repos/o/r/pulls/5/mer\\\nge",
        "echo \"it's\"\ngh api -X PUT repos/o/r/pulls/5/$m 'x'",
        "cat >b.md <<EOF\nnever run gh pr merge here\nEOF",
    ]);
}

#[test]
fn defers_for_reads_and_the_listed_gh_calls() {
    assert_defers(&[
        "gh pr view 5 --json mergeable",
        "gh pr view 5 --json mergeStateStatus --jq .mergeStateStatus",
        "gh pr view $n --json title",
        "gh pr list --state merged",
        "gh pr diff 5 | head",
        "gh pr checks 5",
        "gh pr status",
        r#"gh pr create --draft --base main --title "fix: merge order" --body-file b.md"#,
        r#"gh pr create --draft --base main --title "feat(tooling): ask on a merge call" --body-file "$TMPDIR/b.md""#,
        r#"gh pr comment 5 --body "@claude review""#,
        "gh pr edit 5 --body-file b.md",
        "gh pr ready 5",
        "gh pr checkout 5",
        "sha=$(gh pr view 5 --json headRefOid --jq .headRefOid)",
        "gh run view 1 --log-failed",
        "gh issue list",
        "gh repo view --json nameWithOwner",
        "gh auth status",
        "gh api repos/o/r/pulls/5 --jq .mergeable_state",
        "gh api repos/{owner}/{repo}/pulls/5/comments --paginate",
        "gh api repos/{owner}/{repo}",
        "gh api repos/o/r/branches/merge-queue",
        "gh api repos/o/r/contents/README.md --jq .content",
        "gh api 'repos/o/r/contents/docs?ref=main' -H 'Accept: application/vnd.github.raw'",
        "gh api repos/o/r/git/ref/heads/main --jq .object.sha",
        "gh api repos/o/r/git/refs/heads/main",
        "gh api repos/o/r/git/matching-refs/heads/feature",
        r#"gh api search/issues -f q="is:pr [bot] *""#,
        r#"gh api repos/o/r/pulls/5 --jq '.[] | "\(.id) $x"' | head -5"#,
        r#"gh api repos/o/r/pulls/5 > "$TMPDIR/pr.json" && echo $?"#,
        "gh api repos/o/r/pulls/5 2>&1 | tail -n 3",
        r#"gh api graphql -f query='mutation{resolveReviewThread(input:{threadId:"PRRT_x"}){thread{isResolved}}}'"#,
        r#"gh api graphql -f query='query($n:Int!){repository(owner:"o",name:"r"){pullRequest(number:$n){title}}}' -F n=5"#,
        "git log --oneline origin/main -3",
        "ls .github/workflows",
        "echo $GH_TOKEN_SET high",
        "gh auth status 2>&1 | head -3",
        r#"x="$(gh auth status 2>&1)""#,
        "(gh pr view 5)",
        r#"gh pr "view" 5"#,
        r#"x="$(gh api repos/o/r/pulls/5)""#,
        r#"echo "pr: $(gh pr view 5 --json title)""#,
        r#"gh pr list --search "(draft)""#,
    ]);
}

#[test]
fn defers_for_listed_calls_in_chains_and_compound_commands() {
    assert_defers(&[
        "gh api repos/o/r/pulls/5 && ls | xargs echo",
        "gh auth status; ls",
        "gh auth status && ls",
        "bash -n x.sh; wc -c b.md; gh pr view 5",
        "bash x.sh | wc -c && gh pr view 5",
        "bash x.sh && wc -c b.md && gh pr view 5",
        "ls apps/bench && gh pr view 5",
        "gh api /repos/{owner}/{repo}/pulls/5",
        r#"gh api "repos/{owner}/{repo}?per_page=1""#,
        "gh api search/issues -f q=label:branching",
        "echo y | gh pr comment 5 --body-file -",
        "GH_PAGER=cat GH_REPO=o/r gh pr view 5",
        "GH_HOST=a.b:1,x@y%z+w-v gh pr view 5",
        "A='b c' gh pr view 5",
        "if gh pr view 5; then gh pr diff 5; elif gh pr checks 5; then gh pr list; else gh pr status; fi",
        "while ! gh pr checks 5; do gh pr view 5; done",
        "until gh pr checks 5; do sleep 1; done",
        "{ gh pr view 5; }",
        "echo 'a b' && gh pr view 5",
        r#"echo "a \" b" && gh pr view 5"#,
        r"echo it\'s && gh pr view 5",
        "cat <<<x; gh pr view 5",
        r#"echo "$HOME a$" '# cost $' a#b && gh pr view 5"#,
        "echo $# && gh pr view 5",
    ]);
}

#[test]
fn defers_for_listed_calls_across_lines() {
    assert_defers(&[
        "gh auth status\nls",
        "gh pr view 5 # a note\nls",
        "gh pr view 5 \\\n  --json mergeable",
        "gh pr \\\nview 5",
        "echo \\\\\n gh pr view 5",
        "gh pr view 5\\\n  --json mergeable",
        "gh auth status \\",
        r"echo \ngh.exe pr view 5",
        "bash x.sh\nwc -c b.md\ngh pr view 5",
    ]);
}

#[test]
fn defers_for_inert_calls_that_only_mention_gh() {
    assert_defers(&[
        "echo gh pr merge 5",
        "echo then gh pr view 5",
        r#"echo "x; gh pr view 5""#,
        "echo 'x; gh pr view 5'",
        r#"echo "see (gh pr view 5)""#,
        r#"grep -rn "gh pr merge\|gh api" tools 2>/dev/null | head -5"#,
        r#"git grep -n "gh in a shape" origin/main -- tools"#,
        r#"git commit -m "a gh pr merge is the user's""#,
        "git commit -m 'fix: gh shapes' -m 'the gh call\nsecond line'",
        "git add src/a.rs docs/b.md && git commit -qam 'the gh call'",
        r#"git add -- a && git commit -s --amend --no-edit && git log --grep "gh pr""#,
        "git commit --message='the gh call' --signoff --quiet --all",
        "git commit --message 'the gh call'",
        "git commit -F notes/gh-shapes.md",
        "git commit -Fnotes/gh-shapes.md",
        "git commit --file=notes/gh-shapes.md",
        "git commit --file notes/gh-shapes.md",
    ]);
}

/// A project holding `x` and `tools`, and a link `away` that leads out of it, beside a directory
/// outside the project.
fn project(name: &str) -> TempDir {
    let dir = TempDir::new(name);
    for made in ["project/x", "project/tools/src", "outside"] {
        std::fs::create_dir_all(dir.path().join(made)).expect("make a directory");
    }
    for made in ["outside/file", "project/file"] {
        std::fs::write(dir.path().join(made), "").expect("write a file");
    }
    symlink(dir.path().join("outside"), dir.path().join("project/away")).expect("link out");
    dir
}

fn expect_in_project(dir: &TempDir, want: &str, command: &str) {
    let root = dir.path().join("project");
    let mut gate = hook("push-gate");
    gate.env("CLAUDE_PROJECT_DIR", &root);
    let reason = if want == "ask" { "can merge" } else { "" };
    let cwd = root.to_str().expect("utf-8");
    expect_decision(&mut gate, want, cwd, command, reason);
}

#[test]
fn defers_for_a_mention_after_a_cd_into_the_project() {
    let dir = project("cd-inside");
    for command in [
        r#"cd ./tools && grep -rn "gh api" src"#,
        "cd ./x; echo gh pr merge 5 | head -5",
        "cd ./x && diff ../file ../file | grep gh",
    ] {
        expect_in_project(&dir, "none", command);
    }
}

// With no cwd, a relative target would resolve against the hook's own directory.
#[test]
fn asks_for_a_mention_after_a_cd_from_no_known_directory() {
    let dir = project("cd-no-cwd");
    let root = dir.path().join("project");
    let mut gate = hook("push-gate");
    gate.env("CLAUDE_PROJECT_DIR", &root).current_dir(&root);
    let command = "cd ./x && echo 'gh pr merge 5'";
    expect_decision(&mut gate, "ask", "", command, "can merge");
}

// After a `cd`, only a plain target and no git command: git would run under the config of
// whatever repository holds the directory.
#[test]
fn asks_for_a_mention_after_a_cd_that_is_not_plain_or_with_git() {
    let dir = project("cd-shape");
    for command in [
        "cd - && echo 'gh pr merge 5'",
        "cd && echo 'gh pr merge 5'",
        "cd ./x ./tools && echo 'gh pr merge 5'",
        "cd x && echo 'gh pr merge 5'",
        "cd ./x/.. && echo 'gh pr merge 5'",
        "cd -P ./x && echo 'gh pr merge 5'",
        "cd -- ./x && echo 'gh pr merge 5'",
        "command cd ./x && echo 'gh pr merge 5'",
        "builtin cd ./x && echo 'gh pr merge 5'",
        "cd ./x && git grep -n 'gh pr' -- a",
        "git log --grep 'gh pr' && cd ./x",
        "cd ./x && git add a && echo 'gh pr merge 5'",
        "cd ./x && git commit -m 'gh pr merge 5'",
        "cd ./x && echo 'gh pr merge 5' > run.sh",
        r#"cd ./tools && grep -rn "gh api" src && gh api -X POST repos/o/r/merges"#,
    ] {
        expect_in_project(&dir, "ask", command);
    }
}

#[test]
fn asks_for_a_mention_after_a_cd_that_may_leave_the_project() {
    let dir = project("cd-outside");
    let outside = dir.path().join("outside");
    let outside = format!("cd {} && echo 'gh pr merge 5'", outside.display());
    let root = dir.path().join("project");
    // Both of diff's operands are in the project, and it reads `away` through.
    let diffed = format!("cd ./x && diff -rN . {} | grep gh", root.display());
    for command in [
        outside.as_str(),
        diffed.as_str(),
        r#"cd ./x && cat /proc/self/cwd/../../outside/file | grep -n "gh api""#,
        "cd ./file; echo 'gh pr merge 5'",
        "cd ./away && echo 'gh pr merge 5'",
        "cd ./absent; echo 'gh pr merge 5'",
        "cd ./x && cd ./tools && echo 'gh pr merge 5'",
        r#"cd ./x && cat /etc/hosts | grep -n "gh api""#,
        r#"cd ./x && grep -n "gh api" ../../outside/file"#,
        // Outside only from the starting directory, where a skipped `cd` leaves the shell.
        r#"false && cd ./x; grep -n "gh api" ../outside/file"#,
        r#"cd ./x && grep -n "gh api" ../away/file"#,
    ] {
        expect_in_project(&dir, "ask", command);
    }
    // With no project named, no directory is known to be in it.
    assert_asks(&["cd /tmp && echo 'gh pr merge 5'"]);
}

// The same text where something may run it: a shell, a program that takes commands, a file,
// or a git option that opens an editor or takes a command.
#[test]
fn asks_when_mentioned_text_may_run() {
    assert_asks(&[
        "sh -c 'gh pr merge 5'",
        "echo 'gh pr merge 5' | sh",
        "echo 'gh pr merge 5' | bash -s",
        "echo 'gh pr merge 5' | xargs -0 sh -c",
        "grep -l 'gh pr' notes | xargs rm",
        "echo 'gh pr merge 5' && ./run.sh",
        "echo 'gh pr merge 5' > run.sh",
        "echo 'gh pr merge 5' | tee run.sh",
        "echo 'gh pr merge 5' | sort -o run.sh",
        "echo 'gh pr merge 5' | uniq - run.sh",
        "git log --output=run.sh --grep 'gh pr merge 5'",
        "printf -v 'a[$(gh pr merge 5)]' x",
        "printf '%d' 'a[$(gh pr merge 5)]'",
        "[ 'a[$(gh pr merge 5)]' -eq 1 ]",
        r#"echo "$(gh pr merge 5)""#,
        "'g'h pr merge 5",
        "GIT_EDITOR=sh git commit -m 'gh pr merge 5'",
        "git -c core.editor=sh commit -m 'gh pr merge 5'",
        "git commit -e -m 'gh pr merge 5'",
        "git commit -em 'gh pr merge 5'",
        "git commit -m 'gh pr merge 5' --edit",
        "git commit --edi -m 'gh pr merge 5'",
        "git commit --am -m 'gh pr merge 5'",
        "git commit -S -m 'gh pr merge 5'",
        "echo 'gh pr merge 5' && git commit -C HEAD",
        "git commit --fixup HEAD -m 'gh pr merge 5'",
        "git --no-pager commit -m 'gh pr merge 5'",
        "cd x && git commit -m 'gh pr merge 5'",
        "git commit -t 'gh pr merge 5' -m x",
        "git commit --trailer 'gh pr merge 5' -m x",
        "git commit -m 'gh pr merge 5' && git commit --amend",
        "git commit -m 'gh pr merge 5' notes",
        "git commit -m 'gh pr merge 5' -",
        "echo 'gh pr merge 5' && git commit --message",
        "echo 'gh pr merge 5' && git commit -m",
        "git add -p 'gh pr merge 5'",
        "git rebase -x 'gh pr merge 5' main",
        "git config alias.m '!gh pr merge 5'",
        "git grep -O'gh pr merge 5' x",
    ]);
}

// Heredocs are not read: a text pass that dropped one would also drop the call that the shell
// runs between two quoted `<<` words.
#[test]
fn asks_for_every_heredoc_that_mentions_gh() {
    assert_asks(&[
        "echo \"a <<'EOF'\n\" ; gh api -X PUT repos/o/r/pulls/5/merge ; echo \"\nEOF\nb\"",
        "echo 'a <<\"EOF\"\n' ; gh api -X PUT repos/o/r/pulls/5/merge ; echo '\nEOF\nb'",
        "cat <<'EOF'\nEOF\ngh pr merge 5\ncat <<'EOF'\nEOF",
        "git commit -F - <<'EOF'\nthe gh call\nEOF",
        "cat <<'EOF' | sh\ngh pr merge 5\nEOF",
    ]);
}
