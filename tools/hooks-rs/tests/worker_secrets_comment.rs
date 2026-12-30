mod common;

use common::{git, hook, run, write, TempDir};
use serde_json::{json, Value};

// Put together at build time, so that no leak stands in this file.
const HOME_PATH: &str = concat!("/Use", "rs/someone/x");
const EMAIL: &str = concat!("someone", "@", "example.test");

/// The reason `worker-secrets` gives for refusing the call, or None when it says nothing.
fn refused(work: &TempDir, tool: &str, input: Value) -> Option<String> {
    let payload = json!({"cwd": "/", "tool_name": tool, "tool_input": input});
    let mut call = hook("worker-secrets");
    call.env("CLAUDE_PROJECT_DIR", work.path())
        .env("AGENT_WORK", work.path());
    let out = run(&mut call, &payload.to_string());
    assert_eq!(out.code, 0, "{}", out.text());
    if out.stdout.is_empty() {
        return None;
    }
    let output: Value = serde_json::from_str(&out.stdout).expect("the decision is JSON");
    let output = &output["hookSpecificOutput"];
    assert_eq!(output["permissionDecision"], "deny", "{}", out.stdout);
    output["permissionDecisionReason"]
        .as_str()
        .map(str::to_owned)
}

fn bash(work: &TempDir, command: &str) -> Option<String> {
    refused(work, "Bash", json!({"command": command}))
}

#[test]
fn a_comment_holding_a_leak_is_refused_by_its_kind_and_never_repeated() {
    let work = TempDir::new("leak-kinds");
    let token = format!("ghp_{}", "a1".repeat(18));
    for (kind, leak) in [("path", HOME_PATH), ("email", EMAIL), ("token", &token)] {
        for command in [
            format!("gh issue comment 5 -R o/r --body 'see {leak}'"),
            format!("gh issue comment 5 -R o/r --body='see {leak}'"),
            format!("gh pr comment 5 -b \"see {leak}\""),
            format!("gh -R o/r pr comment 5 --body 'first\nthen {leak}'"),
            format!("gh pr review 5 --comment --body '{leak}'"),
            format!("gh issue close 5 --comment '{leak}'"),
            format!("gh pr close 5 -c '{leak}'"),
            format!("/opt/homebrew/bin/gh issue comment 5 --body '{leak}'"),
            format!("GH issue comment 5 --body '{leak}'"),
            format!("gh issue \\\ncomment 5 --body '{leak}'"),
            format!("gh issue reopen 5 --comment '{leak}'"),
            format!("gh pr reopen 5 -c '{leak}'"),
            format!("gh api repos/o/r/pulls/5/reviews -f body='{leak}'"),
            format!("gh api repos/o/r/pulls/5/reviews -f 'comments[][body]={leak}'"),
            format!("gh api -X PUT repos/o/r/pulls/5/reviews/9/dismissals -f message='{leak}'"),
            format!("gh api graphql -f query='mutation{{addDiscussionReply(input:{{}}){{id}}}}' -f b='{leak}'"),
            format!("gh api repos/o/r/issues/5/comments -f body='{leak}'"),
            format!("gh api repos/o/r/pulls/5/comments/9/replies --raw-field 'body={leak}'"),
            format!("gh api graphql -f query='mutation($b:String!){{addPullRequestReviewThreadReply(input:{{body:$b}}){{clientMutationId}}}}' -f b='{leak}'"),
            format!("gh api repos/o/r/issues/5/comments -F body='{leak}'"),
            format!("gh api repos/o/r/issues/5/comments --field=body='{leak}'"),
            format!("gh pr close 5 -dc '{leak}'"),
            format!("gh api repos/o/r/issues/5/comments -if body='{leak}'"),
            format!("gh pr comment 5 -b'{leak}'"),
            format!("gh pr review 5 -cb'{leak}'"),
            format!("gh issue comment 5 --body 'file://{leak}'"),
            // A quoted argument of punctuation, or empty, ends no command.
            format!("gh api repos/o/r/issues/5/comments --jq '' -f body='{leak}'"),
            format!("gh api repos/o/r/issues/5/comments --jq '()' -f body='{leak}'"),
            format!("gh issue close 5 -r '' -c '{leak}'"),
            format!("gh issue close 5 -r ';' -c '{leak}'"),
            // A repository's folder before the leak does not hide it.
            format!(
                "gh pr comment 5 --body 'see src{} and {leak}'",
                concat!("/ho", "me/index.ts")
            ),
        ] {
            let reason = bash(&work, &command).unwrap_or_else(|| panic!("passed: {command}"));
            let article = if kind == "email" { "an" } else { "a" };
            let named = format!("holding {article} {kind}");
            assert!(reason.contains(&named), "{reason}");
            assert!(!reason.contains(leak), "{reason}");
        }
    }
    // What stands before a home path and is no relative path: a mount or another parent, an
    // option, emphasis, an escape, a colour code or a link's bracket.
    for before in [
        "/var",
        "/System/Volumes/Data",
        "/mnt/c",
        "/usr",
        "/export",
        "/c",
        "cc -I",
        "cc -L",
        "_",
        "\u{1b}[36m",
        "\u{1b}[1;36m",
        "\\u000a",
        "[log](",
        "see(/usr",
        "see[/usr",
        "open(",
        "(-I",
        "\u{1b}[2K",
        "[36m",
        "-F body=@",
        "../..",
        "see[",
        "http:",
        "/opt/a(1)",
        "/opt/a[1]",
        "/opt/a+b",
        "/Volumes/Données",
        "/Volumes/R&D",
        "/a/b,c",
        "/a/My%20Disk",
        "\u{1b}[?25h",
        "\u{1b}[1;1H",
        // Codes whose escape byte was lost.
        "[0m[35m",
        "[35m[K",
        "[2K",
        "[m",
        "error[0m",
        "[38:5:196m",
        "\u{1b}[4:3m",
        "\u{1b}(B",
    ] {
        let command = format!("gh pr comment 5 --body 'at {before}{HOME_PATH}'");
        let reason = bash(&work, &command).unwrap_or_else(|| panic!("passed: {command}"));
        assert!(reason.contains("holding a path"), "{reason}");
    }
}

#[test]
fn a_token_glued_to_its_option_is_refused() {
    let work = TempDir::new("leak-glued");
    let command = format!("gh pr comment 5 -bsk-{}", "a1".repeat(8));
    let reason = bash(&work, &command).unwrap_or_else(|| panic!("passed: {command}"));
    assert!(reason.contains("holding a token"), "{reason}");
}

#[test]
fn a_clean_comment_and_every_other_call_pass() {
    let work = TempDir::new("leak-clean");
    for command in [
        "gh issue comment 5 -R o/r --body 'bump `actions/checkout@v4.1.0` in ~/src, ask @someone'".to_owned(),
        "gh pr comment 5 --body \"see repos/o/r/pulls/5 and git@github.com:o/r\"".to_owned(),
        "gh api graphql -f query='{repository(owner:\"o\",name:\"r\"){pullRequest(number:5){reviewThreads(first:9){totalCount}}}}' | head".to_owned(),
        // A PR body goes in a file, wherever it is.
        format!("gh pr create --title t --body-file {HOME_PATH}"),
        format!("gh pr edit 5 --body-file {HOME_PATH}"),
        format!("gh pr edit 5 --add-label review --body-file {HOME_PATH}"),
        format!("gh -R o/r pr create --label comment --title t --body-file {HOME_PATH}"),
        "gh pr view 5 --json comments,reviews | head".to_owned(),
        "gh pr view 5 | grep review".to_owned(),
        "gh pr view 5\ngrep comment notes".to_owned(),
        "gh api repos/o/r/pulls/5/comments --jq '.[] | select(.body==null)' | head".to_owned(),
        "echo \"$(gh pr view 5 --json url)\"".to_owned(),
        "gh issue comment 5 \\\n --body ok\n".to_owned(),
        "gh issue comment 5 --body 'a \u{2014} b'".to_owned(),
        format!("grep -r 'gh issue comment' {HOME_PATH}"),
        format!("gh pr create --title 'review bot' -F {HOME_PATH}"),
        "gh api repos/o/r/issues -f title=t -f body=b | head".to_owned(),
        "n=$(gh api repos/o/r/pulls/5/comments --jq length); rm -f out.json".to_owned(),
        "gh pr comment 5 -bFixed".to_owned(),
        "gh pr view 5 2>/dev/null | head".to_owned(),
        "gh api repos/o/r/pulls/5/comments 2>/dev/null | head".to_owned(),
        "gh api repos/o/r/pulls/5/comments > out.json; rm -f out.json".to_owned(),
        "git commit -m 'describe `gh pr comment`'".to_owned(),
        "gh api repos/o/r/issues -f title=t > comment.json".to_owned(),
        "echo \"$(cat <<EOF\nit's done\nEOF\n)\"".to_owned(),
        "git commit -m \"$(cat <<'EOF'\nfix: refuse a leak in a comment, see `gh pr view`\nEOF\n)\"".to_owned(),
        // A substitution ends at its own `)`, and a double quote closes.
        "echo \"$(gh api repos/o/r/pulls/5/comments --jq 'length')\"; rm -f out.json".to_owned(),
        "git commit -m \"wip\" -m 'see `gh pr comment`'".to_owned(),
        format!(
            "gh pr comment 5 --body 'see main:src{}'",
            concat!("/ho", "me/x")
        ),
        // A repository's own `home` folder is no home path.
        format!(
            "gh pr comment 5 --body 'see platform{h} and ./home/index.ts'",
            h = concat!("/ho", "me/x")
        ),
        format!(
            "gh pr comment 5 --body 'see src{}'",
            concat!("/ho", "me/index.ts")
        ),
        format!(
            "gh pr comment 5 --body 'see ./x.{}, a_{}, ui{}'",
            concat!("/ho", "me/a"),
            concat!("/ho", "me/b"),
            concat!("/ho", "me/c")
        ),
        format!("gh pr comment 5 --body ui{}", concat!("/ho", "me/c")),
        format!(
            "gh pr comment 5 --body 'see my-app{h}, app/[locale]{h}, app/(shop){h}, @{h} (src{h})'",
            h = concat!("/ho", "me/x")
        ),
        format!(
            "gh pr comment 5 --body 'see\nsrc{h} and\tm{h} and ~/src{h}'",
            h = concat!("/ho", "me/x")
        ),
        format!(
            "gh pr comment 5 --body 'https://github.com/o/r/blob/main/src{h} http://x.test/src{h}'",
            h = concat!("/ho", "me/x")
        ),
    ] {
        assert_eq!(bash(&work, &command), None, "{command}");
    }
}

#[test]
fn a_comment_the_check_cannot_read_is_refused() {
    let work = TempDir::new("leak-unread");
    for command in [
        "gh issue comment 5 --body \"$(cat notes)\"",
        "gh issue comment 5 --body \"`cat notes`\"",
        "gh issue comment 5 --body $NOTES",
        "gh pr comment 5 --body ok | head",
        "gh pr comment 5 --body ok # (see notes",
        "cd x && gh pr comment 5 --body ok",
        "gh pr comment 5 --body ok > out",
        "url=\"$(gh pr comment 5 --body 'ok')\"",
        "echo \"$(gh issue comment 5 --body ok)\"",
        "gh pr view 5 && gh pr comment 5 --body ok",
        "gh pr view 5\ngh pr comment 5 --body ok",
        "echo \"$(gh api graphql -f query='mutation($b:String!){addPullRequestReviewThreadReply(input:{body:$b}){clientMutationId}}' -f b=ok)\"",
        "echo \"$(gh issue -R $(cat repo) comment 5 --body ok)\"",
        "echo \"$(gh api -f body=')' repos/o/r/issues/5/comments)\"",
        "echo \"$(gh api -f body=\")\" repos/o/r/issues/5/comments)\"",
        "echo \"$(gh api repos/o/r/issues/$(cat n)/comments -f body=ok)\"",
        "echo \"$(gh api -f body=a\\) repos/o/r/issues/5/comments)\"",
        "echo \"$(gh api -f body=\"\\\")\" repos/o/r/issues/5/comments)\"",
        "echo \"$(/usr/bin/gh issue comment 5 --body ok)\"",
        "echo \"$(GH issue comment 5 --body ok)\"",
        // A substitution or a redirect in the middle of the call ends no command.
        "gh issue close $(cat n) -c 'ok'",
        "gh issue -R $(cat repo) comment 5 --body 'ok'",
        "gh issue -R $(gh repo view --json nameWithOwner) comment 5 --body 'ok'",
        "(gh issue -R $(cd x; cat repo) comment 5 --body ok)",
        "gh api repos/o/r/issues/5/comments 2>/dev/null -f body=ok",
        "gh api repos/o/r/issues/5/comments 2>&1 -f body=ok",
        "gh api repos/o/r/issues/5/comments > out -f body=ok",
        "gh api repos/o/r/issues/5/comments >| out -f body=ok",
        "gh api repos/o/r/issues/5/comments &> out -f body=ok",
        "gh api graphql 2>/dev/null -f query='mutation{addDiscussionReply(input:{}){id}}'",
        "gh pr close 5 2>/dev/null -c 'ok'",
        "gh pr reopen 5 > out -c 'ok'",
        // Every command of a quoted substitution or of backticks is read.
        "echo \"$(cd x && gh pr comment 5 --body ok)\"",
        "echo `gh pr comment 5 --body ok`",
        "echo \"`cd x; gh pr comment 5 --body ok`\"",
        "gh issue -R $(cat repo | head -1) comment 5 --body 'ok'",
        "echo \"a \\` b\" `gh pr comment 5 --body ok`",
        "echo \"it's `gh pr comment 5 --body ok`\"",
        "cat <<'EOF'\nnotes\nEOF\necho \"$(gh pr comment 5 --body ok)\"",
        // Quoted text that looks like a heredoc opener is none.
        "grep -rn \"cat <<'EOF' >\" docs\nurl=\"$(gh pr comment 5 --body \"$(cat <<'EOF'\nok\nEOF\n)\")\"",
        // A substitution that cannot be split is read by its bare words.
        "url=\"$(gh pr comment 5 --body-file - <<EOF\nit's done\nEOF\n)\"",
        "url=\"$(gh pr comment 5 --body-file - <<\\EOF\nit's done\nEOF\n)\"",
        "gh issue -R $(cat $(ls repo)) comment 5 --body 'ok'",
        "url=$(gh pr view 5 --json url) gh pr comment 5 --body ok",
        "gh pr view 5 | gh pr comment 6 -F -",
        "gh pr view 5 &&>log gh pr comment 6 --body ok",
        "gh pr view 5 > >(gh pr comment 6 -F -)",
        "echo 'x' `gh pr comment 5 --body ok`",
        "gh api graphql -F query=@- <<< 'mutation{addDiscussionReply(input:{}){id}}'",
        "gh pr view 5 < <(gh pr comment 6 --body ok)",
        "gh pr view 5 ||>log gh pr comment 6 --body ok",
        "url=\"$(gh pr view 5; gh pr comment 5 --body-file - <<EOF\nit's done\nEOF\n)\"",
        "cat <<EOF\nit's `gh pr comment 5 --body ok`\nEOF",
        // A `gh` glued to each character that splits the bare words. The call as a whole can be
        // split, so no other check refuses it.
        "echo \"$(cat <<EOF\nit's done\nEOF\ntrue;gh pr comment 5 --body ok)\"",
        "echo \"$(cat <<EOF\nit's done\nEOF\ntrue|gh pr comment 5 --body ok)\"",
        "echo \"$(cat <<EOF\nit's done\nEOF\ntrue&gh pr comment 5 --body ok)\"",
        "echo \"$(cat <<EOF\nit's done\nEOF\n(gh pr comment 5 --body ok))\"",
        "echo \"$(cat <<EOF\nit's done\nEOF\n(gh pr comment))\"",
        "echo \"$(cat <<EOF\nit's done\nEOF\n\"gh\" pr comment 5 --body ok)\"",
        "echo \"$(cat <<EOF\nit's done\nEOF\n'gh' pr comment 5 --body ok)\"",
        "echo \"$(cat <<EOF\nit's done\nEOF\ngh pr comment<body.md -F -)\"",
        "echo \"$(cat <<EOF\nit's done\nEOF\ngh pr comment>log 5 --body ok)\"",
        "echo \"$(cat <<EOF\nit's done\nEOF\necho \"a 'b\" `gh pr comment 5 --body ok` \"c' d\")\"",
    ] {
        let reason = bash(&work, command).unwrap_or_else(|| panic!("passed: {command}"));
        assert!(reason.contains("cannot read"), "{reason}");
    }
}

#[test]
fn a_call_that_only_names_a_comment_command_passes() {
    let work = TempDir::new("leak-named");
    for command in [
        "grep -rn '$(gh pr comment' docs",
        "echo '$(gh pr comment 5)' | cat",
        "git add a && git commit -m 'note $(gh pr comment 5 --body ok)'",
        "gh pr create --title t --body 'see $(gh pr comment 5)'",
        "gh issue edit 5 --body '<(gh pr comment 5)'",
        "cat > notes.md <<'EOF'\nrun `gh pr comment`\nEOF",
        "cat <<'EOF' >> notes.md\nrun `gh pr comment`\nEOF",
        "cat << \"EOF\" > notes\nrun `gh pr review 5`\nEOF",
        "cat <<\\EOF\n$(gh pr comment 5)\nEOF",
        "cat <<EOF\ngh pr comment\nEOF",
        "git commit -F - <<'EOF'\nfix: see `gh pr comment`\nEOF",
        "git commit -m \"$(cat <<'EOF'\nfix: see `gh pr review`\nEOF\n)\"",
        "git commit -q -m \"$(cat <<'EOF'\nfix: refuse a gh pr comment\nEOF\n)\" && git add b",
        "gh pr create --title t --body \"$(cat <<'EOF'\nsee `gh pr comment`\nEOF\n)\"",
        "gh issue edit 5 --body \"$(cat <<'EOF'\nsee `gh pr comment`\nEOF\n)\"",
        "cat >> notes.md <<'EOF'\nrun `gh pr comment`\nEOF",
        "cat >notes.md <<'EOF'\nrun `gh pr comment`\nEOF",
        "cat > n <<'EOF'\nEOF2\ngh pr comment\nEOF",
        "gh pr view 5 && echo '$(gh pr comment 5)'",
        "git commit -m \"$(cat <<'EOF'\nfix(scope): don't (see `x`), it's (a\nwrapped `gh pr comment`) (#1)\nEOF\n)\"",
    ] {
        assert_eq!(bash(&work, command), None, "{command}");
    }
}

#[test]
fn quoted_text_that_names_a_comment_command_passes() {
    let work = TempDir::new("leak-quoted");
    for command in [
        "bash -n setup.sh",
        "bash -c 'gh pr view 5 --json url'",
        // Text that ends in a shell's name is no shell.
        "gh pr comment 5 --body 'run it with /bin/sh'",
        "gh issue comment 5 -R o/fish -b ok",
        "gh pr comment 5 --body bash",
        "bash -n x.sh && git add x.sh && git commit -m 'fix: the gh pr comment check'",
        "bash -n x.sh 2>&1 | grep 'gh pr comment'",
        "trap 'rm -f t' EXIT; rg 'gh pr comment' docs",
        "rg 'gh pr comment' docs; rg -n trap tools",
        "rg -n 'gh pr comment' -t sh",
        "rg 'gh pr comment' docs || bash -n x.sh",
        "rg -t sh 'gh pr comment' plugins",
        "rg -t sh 'gh pr comment' plugins 2>/dev/null",
        "rg -t sh 'gh pr comment' \\\n plugins",
        "grep -e sh -e 'gh pr comment' docs 2>&1 | head",
        "rg 'gh pr comment' docs | grep -v bash",
        "grep -e sh -e 'gh pr comment' docs",
        "egrep -e sh -e 'gh pr comment' docs",
        "fgrep -e sh -e 'gh pr comment' docs",
        "find . -name 'see /bin/sh' -o -name 'gh pr comment'",
        "echo 'see /bin/sh' 'gh pr comment'",
        "gh search issues -R o/fish 'gh pr comment'",
        "bash -n x.sh &&>log rg 'gh pr comment' docs",
        "bash -n x.sh ||>log rg 'gh pr comment' docs",
        "rg 'gh pr comment' docs | head; bash -n x.sh",
        "bash -c 'gh api repos/o/r'; true; bash -f comment.sh",
    ] {
        assert_eq!(bash(&work, command), None, "{command}");
    }
}

#[test]
fn a_heredoc_folds_only_by_a_plain_delimiter_and_a_plain_path() {
    let work = TempDir::new("leak-delimiter");
    for command in [
        "cat <<\t'EOF'\ngh pr comment\nEOF",
        "cat <<_EOF\ngh pr comment\n_EOF",
        "cat <<'END_OF-IT'\ngh pr comment\nEND_OF-IT",
        "cat > /a/my-notes_1.md <<'EOF'\nrun `gh pr comment`\nEOF",
        "cat <<'EOF' >> /a/my-notes_1.md\nrun `gh pr comment`\nEOF",
        // A quote inside backticks opens none.
        "git commit -m \"$(cat <<'EOF'\nsee `'` in `gh pr comment`\nEOF\n)\"",
    ] {
        assert_eq!(bash(&work, command), None, "{command}");
    }
    let bodies = [
        "# (\n)",
        "true;# (\n)",
        "\"`\"",
        "$(x)",
        "${x}",
        "$'x'",
        "$\"x\"",
    ]
    .map(|body| format!("git commit -m \"$(cat <<'EOF'\n{body}\ngh pr comment\nEOF\n)\""));
    let others = [
        "git commit -m \"$(cat <<'EOF'\nEOFx `gh pr comment`\nEOF\n)\"",
        "cat <<'E F'\n`gh pr comment`\nE F",
        "cat > $(id) <<'EOF'\n`gh pr comment`\nEOF",
        "cat 2> notes.md <<'EOF'\n`gh pr comment`\nEOF",
    ];
    for command in bodies.iter().map(String::as_str).chain(others) {
        let reason = bash(&work, command).unwrap_or_else(|| panic!("passed: {command}"));
        assert!(reason.contains("cannot read"), "{command}: {reason}");
    }
}

#[test]
fn a_comment_command_in_any_other_shape_is_read() {
    let work = TempDir::new("leak-shapes");
    for command in [
        "git grep \"$(cat <<'W'\n--open-files-in-pager=/usr/bin/env gh issue comment 5 -F\nW\n)\" TODO",
        "gh api graphql -f query=\"$(cat <<'EOF'\nmutation{addComment(input:{}){clientMutationId}}\nEOF\n)\"",
        "git -c alias.x='!echo $(gh pr comment 5 --body ok)' x",
        "cat <<'EOF'\na \\\nEOF\ngh pr comment 5 --body ok\ncat <<'EOF'\nb\nEOF",
        "echo a # <<'EOF'\ngh pr comment 5 --body ok\nEOF",
        "echo $((1 << x))\ngh pr comment 5 --body ok\nx",
        "git commit -m \"$(cat <<'EOF'\nEOF)\"; gh pr comment 5 --body ok\nEOF\n)\"",
        "echo '$(gh pr comment 5 --body ok)' | sh",
        "cat > hook <<'EOF'\n`gh pr comment`\nEOF\ngit commit -m x",
        "cat <<'EOF' | sh\ngh pr comment 5 --body ok\nEOF",
        "echo \"'$(gh pr comment 5 --body ok)'\"",
        "cat <<EOF\n'$(gh pr comment 5 --body ok)'\nEOF",
        "bash -c 'gh pr comment 5 --body ok'",
        "bash -c \"bash -c 'gh pr comment 5 --body ok'\"",
        "bash -c 'echo `gh pr comment 5 --body ok`'",
        "sh -c $'gh pr comment 5 --body ok'",
        "bash -c gh\\ pr\\ comment\\ 5",
        "bash <<< 'gh pr comment 5 --body ok'",
        "/bin/zsh -c 'gh pr comment 5 --body ok' gh",
        "$SHELL -c 'gh pr comment 5 --body ok'",
        "eval 'gh pr' 'comment 5 --body ok'",
        "trap 'gh pr comment 5 --body ok' EXIT",
        "echo 'gh pr comment 5 --body ok' | sh",
        "cat <<EOF\ngh (\nEOF\ngh pr comment 5 --body ok",
        "cat <<EOF\ngh (\nEOF\ngh pr comment 5 --body ok # )",
        "cat <<EOF\ngh (\nEOF\ngh pr comment 5 --body ok\ncat <<EOF\n)\nEOF",
        "cat <<EOF\ngh (\nEOF\ngh pr view 5; gh pr comment 5 --body ok",
        "cat <<EOF\ngh (\nEOF\ngh pr view 5 && gh pr comment 5 --body ok",
        "echo \"$(bash -c 'gh pr comment 5 --body ok')\"",
        "echo `bash -c 'gh pr comment 5 --body ok'`",
        "gh pr view $(bash -c 'gh pr comment 5 --body ok')",
        "echo 'gh pr comment 5 --body ok' 2>&1 | sh",
        "(echo 'gh pr comment 5 --body ok') | sh",
        "{ echo 'gh pr comment 5 --body ok'; } | sh",
        "echo 'gh pr comment 5 --body ok' |\nsh",
        "${SHELL} -c 'gh pr comment 5 --body ok'",
        "gh pr view 5\nbash -c 'gh pr comment 5 --body ok'",
        "bash -c 'gh pr \\\ncomment 5 --body ok'",
        "bash 2>&1 -c 'gh pr comment 5 --body ok'",
        "bash $(echo -c) 'gh pr comment 5 --body ok'",
        "echo 'gh pr comment 5 --body ok' | grep -v bash | sh",
        "rg x docs | xargs bash -c 'gh pr comment 5 --body ok'",
        "rg --pre sh 'gh pr comment' docs",
        "rg --pre=/bin/sh 'gh pr comment' docs",
        "p=--pre; rg $p sh 'gh pr comment' docs",
        "rg() { \"$@\"; }; rg bash -c 'gh pr comment 5 --body ok'",
        "eval true '|>log; gh pr comment 5 --body ok'",
        "rg() { \"$@\"; }; echo \"$(rg bash -c 'gh pr comment 5 --body ok' 2>&1)\"",
        "rg() { \"$@\"; }; echo \"$(rg bash -c 'gh pr comment 5 --body ok')\"",
        "rg x =(bash -c 'gh pr comment 5 --body ok'; true)",
        "rg x docs ;>log bash -c 'gh pr comment 5 --body ok'",
        "grep x docs ;>log bash -c 'gh pr comment 5 --body ok'",
        "rg x docs |<f bash -c 'gh pr comment 5 --body ok'",
        "rg x docs &<f bash -c 'gh pr comment 5 --body ok'",
        "gh pr view 5 ;>log bash -c 'gh pr comment 5 --body ok'",
        "gh pr view 5 &<f bash -c 'gh pr comment 5 --body ok'",
        ">grep bash -c 'gh pr comment 5 --body ok'",
        ">gh bash -c 'gh pr comment 5 --body ok'",
        "true ;>gh bash -c 'gh pr comment 5 --body ok'",
        "true &<gh bash -c 'gh pr comment 5 --body ok'",
        "rg x docs |>log bash -c 'gh pr comment 5 --body ok'",
        "gh pr view 5 | bash -c 'gh pr comment 5 --body ok'",
        "gh pr view 5 |>log bash -c 'gh pr comment 5 --body ok'",
        "true &&>rg bash -c 'gh pr comment 5 --body ok'",
        "grep -f x sh 'gh pr comment'",
        "grep x <(bash -c 'gh pr comment 5 --body ok')",
        "case x in a) true;; grep) bash -c 'gh pr comment 5 --body ok';; esac",
        "bash -c \"true; grep x <(bash -c 'gh pr comment 5 --body ok')\"",
        "bash -c \"echo ';' ; grep bash -c 'gh pr comment 5 --body ok'\"",
        "env bash -c 'gh pr comment 5 --body ok'",
        "timeout 5 bash -c 'gh pr comment 5 --body ok'",
        "sudo bash -c 'gh pr comment 5 --body ok'",
        // Each is a heredoc that does not fold.
        // Bash 3.2 reads these bodies for the end of the `$(`.
        "git commit -m \"$(cat <<'EOF'\nit's `gh pr comment`\nEOF\n)\" ; echo ' )\" ; gh pr comment 5 --body ok # '",
        "git commit -m \"$(cat <<'EOF'\n\"`\"`\" `gh pr comment`\nEOF\n)\"",
        "git commit -m \"$(cat <<'EOF'\n$[ `gh pr comment`\nEOF\n)\"",
        "git commit -m \"$(cat <<'EOF'\na )\" ; gh pr comment 5 --body ok ; echo \"\nEOF\n)\"",
        "git commit -m \"$(cat <<'EOF'\n1) see `gh pr comment 5 --body ok`\nEOF\n)\"",
        "git commit -m \"$(cat <<'EOF'\na \\(x)\" ; gh pr comment 5 --body ok ; echo \"\nEOF\n)\"",
        "git commit -m \"$(cat <<'EOF'\na # (\nb )\" ; gh pr comment 5 --body ok\nEOF\n)\"",
        "git commit -m \"$(cat <<'EOF'\n(' \")\" ; gh pr comment 5 --body ok\nEOF\n)\"",
        "git commit -m \"$(cat <<'EOF'\n:( `gh pr comment`\nEOF\n)\"",
        "cat > .git/config <<'EOF'\n`gh pr comment`\nEOF\ngh pr create --title t --body b",
        "cat <<-EOF\nx\nEOF\ngh pr comment 5 --body ok\n-EOF",
        "cat <<'EOF'\n`gh pr comment 5`",
        "cat <<EOF\nEO\\\nF\ngh pr comment 5 --body ok\nEOF",
        "echo '<<\ncat <<E\n'; gh pr comment 5 --body ok; echo '\nE\n'",
        "git commit -m \"$(cat <<'EOF'\nx\nEOF\ngh pr comment 5 --body ok\n)\"",
        "git commit -m \"$(cat <<'EOF' | sh\ngh pr comment 5 --body ok\nEOF\n)\"",
        "cat <<'EOF' > out; gh pr comment 5 --body ok\nx\nEOF",
        "cat <<'EOF' > hook\n`gh pr comment`\nEOF\ngit commit -m x",
        "cat > hook <<'EOF'\n`gh pr comment`\nEOF\ncat <<'EOF'\nx\nEOF\ngit commit -m x",
        "cat > a <<'EOF' > b\n`gh pr comment`\nEOF",
        "<<'EOF'\n`gh pr comment`\nEOF",
        "sort <<'EOF' > out\n`gh pr comment`\nEOF",
    ] {
        let reason = bash(&work, command).unwrap_or_else(|| panic!("passed: {command}"));
        assert!(reason.contains("cannot read"), "{command}: {reason}");
    }
}

#[test]
fn an_api_field_is_a_file_only_when_its_value_opens_with_an_at() {
    let work = TempDir::new("leak-field");
    let clean = work.path().join("handoffs/clean.md");
    write(&clean, "all good\n");
    let clean = clean.display();
    for field in ["-F body=", "--field body=", "--field=body=", "-Fbody="] {
        let command = format!("gh api repos/o/r/issues/5/comments {field}{EMAIL}=@{clean}");
        let reason = bash(&work, &command).unwrap_or_else(|| panic!("passed: {command}"));
        assert!(reason.contains("holding an email"), "{reason}");
        let command = format!("gh api repos/o/r/issues/5/comments {field}@{clean}");
        assert_eq!(bash(&work, &command), None, "{command}");
    }
}

#[test]
fn a_comment_file_is_scanned_under_handoffs_and_refused_elsewhere() {
    let work = TempDir::new("leak-files");
    let at = |name: &str| work.path().join(name).display().to_string();
    write(&work.path().join("handoffs/clean.md"), "all good\n");
    write(
        &work.path().join("handoffs/leak.md"),
        &format!("see {HOME_PATH}\n"),
    );
    write(&work.path().join("outside.md"), "all good\n");
    std::os::unix::fs::symlink(at("outside.md"), work.path().join("handoffs/link.md"))
        .expect("a link");
    let made = std::process::Command::new("mkfifo")
        .arg(at("handoffs/pipe"))
        .status();
    assert!(made.is_ok_and(|status| status.success()), "mkfifo");
    let clean = at("handoffs/clean.md");
    for command in [
        format!("gh issue comment 5 --body-file {clean}"),
        format!("gh pr comment 5 -F {clean}"),
        format!("gh api repos/o/r/issues/5/comments -F body=@{clean}"),
    ] {
        assert_eq!(bash(&work, &command), None, "{command}");
    }
    let leak = at("handoffs/leak.md");
    for command in [
        format!("gh issue comment 5 --body-file={leak}"),
        format!("gh pr comment 5 -F{leak}"),
        format!("gh api repos/o/r/issues/5/comments --field body=@{leak}"),
        format!("gh api repos/o/r/issues/5/comments -F body=@{leak}"),
        format!("gh api repos/o/r/issues/5/comments -Fbody=@{leak}"),
        format!("gh api repos/o/r/issues/5/comments --field=body=@{leak}"),
        format!("gh api repos/o/r/issues/5/comments -F=body=@{leak}"),
        format!("gh api repos/o/r/issues/5/comments -iF=body=@{leak}"),
        format!("gh api repos/o/r/issues/5/comments --input {leak}"),
        format!("gh pr review 5 -cF {leak}"),
        format!("gh pr review 5 -rF {leak}"),
        format!("gh pr review 5 -aF{leak}"),
        format!("gh pr comment 5 -eF {leak}"),
        format!("gh issue comment 5 -wF {leak}"),
        format!("gh api repos/o/r/issues/5/comments -iF body=@{leak}"),
    ] {
        let reason = bash(&work, &command).unwrap_or_else(|| panic!("passed: {command}"));
        assert!(reason.contains("holding a path"), "{reason}");
    }
    // A graphql body from a file is read whatever its name, an escaped newline before the path
    // included.
    write(&work.path().join("handoffs/review.json"), HOME_PATH);
    for escape in ["n", "r", "t"] {
        write(
            &work.path().join("handoffs/q.json"),
            &format!("{{\"b\":\"see\\{escape}{HOME_PATH}\"}}"),
        );
        for name in ["handoffs/review.json", "handoffs/q.json"] {
            let command = format!("gh api graphql --input {}", at(name));
            let reason = bash(&work, &command).unwrap_or_else(|| panic!("passed: {command}"));
            assert!(reason.contains("holding a path"), "{reason}");
        }
    }
    write(&work.path().join("handoffs/q.json"), "{}");
    let command = format!("gh api graphql --input={}", at("handoffs/q.json"));
    assert_eq!(bash(&work, &command), None, "{command}");
    write(&work.path().join("q.json"), "{}");
    let command = format!("gh api graphql --input {}", at("q.json"));
    let reason = bash(&work, &command).unwrap_or_else(|| panic!("passed: {command}"));
    assert!(reason.contains("handoffs/"), "{reason}");
    for file in [
        at("outside.md"),
        at("handoffs/link.md"),
        at("handoffs/../outside.md"),
        at("handoffs/missing.md"),
        at("handoffs"),
        at("handoffs/pipe"),
        "notes.md".to_owned(),
        "-".to_owned(),
    ] {
        let command = format!("gh issue comment 5 --body-file {file}");
        let reason = bash(&work, &command).unwrap_or_else(|| panic!("passed: {command}"));
        assert!(reason.contains("handoffs/"), "{reason}");
    }
    // A relative path is the command's, not the hook's, even where the hook would find it.
    let command = "gh issue comment 5 --body-file handoffs/clean.md";
    let payload = json!({"cwd": "/", "tool_name": "Bash", "tool_input": {"command": command}});
    let mut call = hook("worker-secrets");
    call.env("AGENT_WORK", work.path()).current_dir(work.path());
    let out = run(&mut call, &payload.to_string());
    assert!(out.stdout.contains("deny"), "{}", out.text());
}

#[test]
fn an_mcp_body_or_comment_is_scanned_and_another_string_is_not() {
    let work = TempDir::new("leak-mcp");
    for input in [
        json!({"body": HOME_PATH}),
        json!({"comment": {"text": EMAIL}}),
        json!({"comments": [{"body": HOME_PATH}]}),
        json!({"comment": [EMAIL]}),
    ] {
        assert!(
            refused(&work, "mcp__t__save", input.clone()).is_some(),
            "{input}"
        );
    }
    assert_eq!(
        refused(&work, "mcp__t__search", json!({"query": EMAIL})),
        None
    );
    assert_eq!(
        refused(&work, "mcp__t__save", json!({"body": "all good"})),
        None
    );
}

#[test]
fn a_tracker_write_key_is_scanned_and_its_ticket_key_is_not() {
    let work = TempDir::new("leak-tracker");
    git(work.path(), &["init", "--quiet"]);
    write(
        &work.path().join(".claude/project.env"),
        "WORKER_TRACKER_OWN_KEYS='id commentBody'\n",
    );
    let denied = |input: Value| {
        let payload = json!({"cwd": "/", "tool_name": "mcp__t__save", "tool_input": input});
        let mut call = hook("worker-secrets");
        call.env("CLAUDE_PROJECT_DIR", work.path())
            .env("AGENT_WORK", work.path());
        run(&mut call, &payload.to_string()).stdout.contains("deny")
    };
    assert!(denied(json!({"id": "5", "commentBody": HOME_PATH})));
    assert!(!denied(json!({"id": EMAIL})));

    // A worktree, which holds no `project.env` here, does not decide which keys are scanned.
    git(
        work.path(),
        &["commit", "--quiet", "--allow-empty", "-m", "a"],
    );
    git(
        work.path(),
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "feature/w",
            ".worktrees/w",
        ],
    );
    let payload = json!({"cwd": "/", "tool_name": "mcp__t__save",
        "tool_input": {"commentBody": HOME_PATH}});
    let mut call = hook("worker-secrets");
    call.env("CLAUDE_PROJECT_DIR", work.path().join(".worktrees/w"))
        .env("AGENT_WORK", work.path());
    assert!(run(&mut call, &payload.to_string()).stdout.contains("deny"));
}
