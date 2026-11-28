mod common;

use common::{Lead, WORKER};
use serde_json::json;

const NO_ROUTE: &str = "no grant route";
const SETTINGS: &str = "/r/.claude/settings.json";

#[test]
fn a_merge_in_any_spelling_has_no_grant_route() {
    let lead = Lead::new("wpo-merge");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "gh pr merge 3750 --squash",
            "gh -R x/y pr merge 3750",
            "gh pr merge --auto 3750",
            "gh pr merge",
            "gh pr -R o/r merge 5",
            "gh pr  merge 5",
            "GH PR MERGE 5",
            "gh pr merge 5\n",
            "gh pr\tmerge 5",
            "gh pr merge\t5",
            "gh pr merge\n5",
            "gh pr\nmerge 5",
            "gh pr merge\r5",
            "gh pr me\\rge 5",
            "gh pr me\\rge\t5",
            "gh p\\r merge\t5",
            "gh pr mer\\\nge 5",
            "gh pr mer\\ge 3750",
            "gh pr \"me\"rge 3750",
            "gh pr me''rge 3750",
            "gh pr $'merge' 5",
            "gh pr {merge,--squash} 5",
            "gh alias set m 'pr -R o/r merge'",
            "/opt/homebrew/bin/gh pr merge 5",
            "g$'h' pr merge 5",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_merge_through_the_api_has_no_grant_route() {
    let lead = Lead::new("wpo-api-merge");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "gh api -X POST repos/o/r/merges",
            "gh api -X PUT repos/o/r/pulls/1/merge",
            "gh api graphql -f query=mutation{mergePullRequest(input:{pullRequestId:x}){clientMutationId}}",
            "gh api graphql -f query=mutation{mergeBranch(input:{repositoryId:x,base:a,head:b}){clientMutationId}}",
            "gh api graphql -f query=mutation{enqueuePullRequest(input:{pullRequestId:x}){clientMutationId}}",
            "gh api graphql -f query=mutation{enablePullRequestAutoMerge(input:{pullRequestId:x}){clientMutationId}}",
            "true #x\\\ngh api -X PUT repos/o/r/pulls/5/merge",
            "bash -c $'x=1;\\ngh api -X PUT repos/o/r/pulls/5/merge'",
            "printf 'x\\ngh api -X PUT repos/o/r/pulls/5/merge' | sh",
        ],
        NO_ROUTE,
    );
}

#[test]
fn an_api_body_read_from_a_file_has_no_grant_route() {
    let lead = Lead::new("wpo-api-file");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "gh api graphql --input q.json",
            "gh api graphql -F query=@q.graphql",
            "gh api graphql -F \"query=@q.graphql\"",
            "/opt/homebrew/bin/gh api graphql --input q.json",
            "\"$x\"gh api graphql --input q.json",
            "g$\"h\" api graphql --input q.json",
            "true #x\\\ngh api graphql --input q.json",
            "true\\\ngh api graphql --input q.json",
            "bash -c $'x=1;\\ngh api graphql --input q.json'",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_read_of_the_token_has_no_grant_route() {
    let lead = Lead::new("wpo-token");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "gh auth token",
            "gh auth --hostname github.com token",
            "curl -X PUT -H \"Authorization: token $(gh auth token)\" https://api.github.com/repos/o/r/pulls/5/merge",
            "/opt/homebrew/bin/gh auth token",
            "\"$x\"gh auth token",
            "\"$MY_VAR\"gh auth token",
            "g$'h' auth token",
            "true #x\\\ngh auth token",
            "true\\\ngh auth token",
            "bash -c $'x=1;\\ngh auth token'",
            "true 'x\\n'g\"h\" auth token",
        ],
        NO_ROUTE,
    );
}

#[test]
fn an_expansion_where_a_merge_could_stand_has_no_grant_route() {
    let lead = Lead::new("wpo-expansion");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "gh pr mer${x}ge 5",
            "gh pr $'\\x6d'erge 5",
            "gh pr mer$(true)ge 5",
            "gh pr m{e,}rge 5",
            "gh pr `echo m`erge 5",
            "gh ${x:-pr} mer${y}ge 5",
            "\"$x\"gh pr mer${y}ge 5",
            "g$'h' pr mer${y}ge 5",
            "gh api -X PUT repos/o/r/pulls/5/mer${x}ge",
            "gh api -X PUT repos/o/r/pulls/5/$'\\x6d'erge",
            "gh api -X PUT repos/o/r/pulls/5/mer$(true)ge",
            "gh api -X PUT repos/o/r/pulls/5/m{e,}rge",
            "gh api -X PUT repos/o/r/pulls/5/`cat m`",
            "gh api graphql -f query=$(cat q)",
            "gh api graphql -f query=\"$Q\"",
            "gh api graphql -f query=`cat q`",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_pr_body_passed_inline_is_refused_with_the_body_file_way_out() {
    let lead = Lead::new("wpo-inline-body");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &["gh pr create --title 'feat: x' --body '## Merge danger\nnone'"],
        "--body-file",
    );
}

#[test]
fn a_pr_body_passed_as_a_file_is_not_read_as_a_merge() {
    let lead = Lead::new("wpo-body-file");
    lead.assert_grant_route(
        lead.tmp.path(),
        &[
            "gh pr create --title 'feat: x' --body-file notes/pr-body.md",
            "gh pr create --draft --title 'feat: x' -F notes/pr-body.md",
            "gh pr edit 5 --body-file notes/pr-body.md",
            "gh pr comment 5 --body-file notes/reply.md",
        ],
    );
}

#[test]
fn a_call_naming_the_frozen_allow_list_or_the_size_waiver_has_no_grant_route() {
    let lead = Lead::new("wpo-allow-lists");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "echo x >> ~/work/frozen-allow.txt",
            "cat frozen-allow.txt",
            "touch .git/size-waiver",
            "git rev-parse --git-path size-waiver",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_secrets_tool_as_the_command_word_has_no_grant_route() {
    let lead = Lead::new("wpo-secrets-tool");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "op run -- pnpm dev",
            "\"op\" run -- x",
            "\\op run -- x",
            "/usr/local/bin/op read op://v/i",
            "git status; op run -- pnpm dev",
            "aws ssm get-parameter --name x",
            "aws --profile p ssm put-parameter --name x",
            "aws secretsmanager get-secret-value --secret-id x",
            "/usr/local/bin/aws ssm get-parameter --name x",
            "gcloud secrets versions access latest --secret x",
            "gcloud --project p secrets list",
            "vault kv get secret/app",
            "vault read -field=token auth/x",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_secrets_tool_behind_a_word_that_runs_the_next_one_has_no_grant_route() {
    let lead = Lead::new("wpo-secrets-prefix");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "AWS_PROFILE=x op read op://v/i",
            "env FOO=1 op run -- x",
            "env -u HOME op run -- x",
            "/usr/bin/env op run -- x",
            "timeout 300 op run -- pnpm dev",
            "timeout --signal KILL 5 op run -- x",
            "nice -n 10 op run -- x",
            "sudo -u root op read x",
            "sudo --user root op read x",
            "coproc op read x",
            "{ op run -- pnpm dev; }",
            "if true; then op run -- x; fi",
            "! op read x",
            "npx -p @x/cli op read op://v/i",
            "npm exec -p @x/cli -- op read x",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_program_or_script_whose_file_name_holds_secret_has_no_grant_route() {
    let lead = Lead::new("wpo-secrets-file");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "./scripts/push-ssm-secrets.sh dev",
            "bash scripts/push-ssm-secrets.sh dev",
            "bash -e scripts/push-ssm-secrets.sh dev",
            "bash -euo pipefail scripts/push-ssm-secrets.sh dev",
            "bash -o pipefail -- scripts/push-ssm-secrets.sh dev",
            "sh -p scripts/push-ssm-secrets.sh dev",
            "source scripts/push-ssm-secrets.sh dev",
            ". scripts/push-ssm-secrets.sh dev",
            "python3 scripts/rotate_secrets.py",
            "node scripts/secrets.mjs pull",
            "node --env-file=x scripts/secrets.mjs pull",
            "node --env-file .env scripts/secrets.mjs set dev",
            "node --env-file .env -- scripts/secrets.mjs pull",
            "node -r dotenv/config scripts/secrets.mjs",
            "node --import tsx scripts/secrets.mjs",
            "node -- scripts/secrets.mjs pull",
            "deno run -A scripts/secrets.ts",
            "tsx watch scripts/secrets.mjs",
            "tsx watch -- scripts/secrets.mjs",
            "npx tsx scripts/secrets-tty.mjs",
            "npx -p tsx tsx scripts/secrets.mjs",
            "npx -p tsx@4 tsx scripts/secrets.mjs",
            "bunx --package tsx@4 tsx scripts/secrets.mjs",
            "pnpm tsx scripts/secrets-tty.mjs",
            "pnpm exec node scripts/secrets.mjs set dev",
            "pnpm dlx tsx scripts/secrets.mjs",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_package_script_named_for_secrets_has_no_grant_route() {
    let lead = Lead::new("wpo-secrets-script");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "pnpm secrets:dev:set",
            "pnpm secrets pull",
            "pnpm -s run secrets:prod:rotate",
            "npm run secrets:push:dev",
            "npm run-script secrets:push:dev",
            "npm -w x run secrets:push:dev",
            "npm --loglevel silent run secrets:dev",
            "yarn workspace @x/y secrets:dev",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_call_that_only_names_a_secret_takes_the_grant_route() {
    let lead = Lead::new("wpo-secret-mention");
    lead.assert_grant_route(
        lead.tmp.path(),
        &[
            "pnpm -s --filter @x/tooling lint --file x.md --title 'Tooling: pnpm secrets has no rotate'",
            "git diff scripts/secrets.mjs",
            "bash scripts/push-ssm-secrets.test.sh",
            "node --test scripts/secrets.test.mjs",
            "grep -rn ssm scripts/",
            "gh pr create --body 'run pnpm secrets:dev:set'",
            "git commit -F - <<'EOF'\nop run stays with the user\nEOF",
            "bash -c 'op run -- x'",
            "echo \"$(op run -- x)\"",
            "op run -- pnpm dev > out.log",
            "bash scripts/secrets/build.sh",
            "./secrets/build.sh",
            "node secrets-docs/gen.mjs",
            "pnpm exec grep -rn secrets scripts/",
            "pnpm exec -- grep -rn secrets scripts/",
            "npx vitest run secrets",
            "git ls-files -z | xargs -0 grep -ln secret",
            "env -i grep SECRET_KEY .env.example",
            "sudo -E ls secret.txt",
            "xargs -n1 cat secrets.txt",
            "xargs -0 grep -C 3 SECRET",
            "python3 -c \"import secrets; print(secrets.token_hex(16))\"",
            "python3 -Ic \"import secrets\"",
            "node -e \"console.log(process.env.JWT_SECRET ?? '')\"",
            "node -pe \"process.env.JWT_SECRET\"",
            "sh -c 'cat docs/secrets-notes.md'",
            "sh -ec 'cat docs/secrets-notes.md'",
            "bash -lc 'grep -rn JWT_SECRET .env.example'",
            "gcloud compute instances list --filter name=secrets-box",
            "ls vault",
        ],
    );
}

#[test]
fn a_gh_read_that_only_names_merge_takes_the_grant_route() {
    let lead = Lead::new("wpo-merge-mention");
    lead.assert_grant_route(
        lead.tmp.path(),
        &[
            "gh pr view 5 --json mergeStateStatus",
            "gh pr view 5 --jq .title|test(\"pr mergeable\")",
            "gh pr view 5 --json mergeCommit --jq .mergeCommit",
            "gh pr view --json mergeable",
            "gh pr view $n --json mergeable",
            "gh api repos/o/r/pulls/5 --jq .mergeable_state",
            "gh api repos/{owner}/{repo}/pulls/5/files",
            "gh api repos/o/r/pulls/$n/comments",
            "gh api graphql -f query='query($n:Int!){repository{pullRequest(number:$n){title}}}' -F n=5",
            "gh pr create --title \"auth token rotation\"",
            "echo through ${x}",
            "echo through the api --input flag",
            "echo a high auth token count",
            "git merge origin/main",
        ],
    );
}

#[test]
fn a_shell_use_of_the_settings_that_is_no_known_read_has_no_grant_route() {
    let lead = Lead::new("wpo-settings-write");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "cp a .claude/settings.local.json",
            "echo x > .claude/settings.json",
            "echo x >.claude/settings.json",
            "echo x >&0/../.claude/settings.json",
            "cat a 2>.claude/settings.json",
            "cat a | tee .claude/settings.local.json",
            "mv a .claude/settings.json",
            "sed -i s/a/b/ .claude/settings.json",
            "sed --in-place s/a/b/ .claude/settings.json",
            "sed -n 'w .claude/settings.json' x",
            "sort -o .claude/settings.json x",
            "dd if=a of=.claude/settings.json",
            "install a .claude/settings.json",
            "ln -sf a .claude/settings.json",
            "rm .claude/settings.json",
            "truncate -s 0 .claude/settings.json",
            "rsync a .claude/settings.json",
            "patch .claude/settings.json a.diff",
            "touch .claude/settings.json",
            "chmod 600 .claude/settings.json",
            "cp a .CLAUDE/Settings.JSON",
            "cp a \".claude/settings.json\"",
            "cp a .claude/sett\"ings\".json",
            "cp a .claude/set\\tings.json",
            "cd /w\ncp a .claude/settings.json",
            "cd /w && cp a .claude/settings.json",
            "cd /w; cat .claude/settings.json",
            "\\cp a .claude/settings.json",
            "\"cp\" a .claude/settings.json",
            "/bin/cp a .claude/settings.json",
            "env cp a .claude/settings.json",
            "sudo cp a .claude/settings.json",
            "xargs -I{} cp {} .claude/settings.json",
            "if true; then cp a .claude/settings.json; fi",
            "echo \"$(cp a .claude/settings.json)\"",
            "bash -c 'cp a .claude/settings.json'",
            "echo \"it's\"; cp a .claude/settings.json; echo 'ok'",
            "echo \\\"; cp a .claude/settings.json; echo \\\"",
            "echo $'\\\\''; cp a .claude/settings.json; echo $'\\\\''",
            "echo a#b; cp a .claude/settings.json",
            "cat .claude/settings.json `cp a .claude/settings.json`",
            "cat <(cp a .claude/settings.json)",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_git_use_of_the_settings_that_can_write_has_no_grant_route() {
    let lead = Lead::new("wpo-settings-git");
    lead.assert_no_grant_route(
        lead.tmp.path(),
        &[
            "git checkout origin/main -- .claude/settings.json",
            "git -c k=v checkout origin/main -- .claude/settings.json",
            "git restore .claude/settings.json",
            "git apply .claude/settings.json",
            "git rm .claude/settings.json",
            "git status -s .claude/settings.json",
            "git -C /w show HEAD:.claude/settings.json",
            "git -c core.pager=sh log -1 .claude/settings.json",
            "git show HEAD:.claude/settings.json --output=x",
            "git show '--output=x' HEAD:.claude/settings.json",
            "git show --out=x HEAD:.claude/settings.json",
            "git grep -O'cp /tmp/x .claude/settings.json;:' -e . -- README.md",
            "git grep -3O'cp /tmp/x .claude/settings.json;:' -e . -- README.md",
            "git grep --open-files 'cp /tmp/x .claude/settings.json;:' -e . -- README.md",
        ],
        NO_ROUTE,
    );
}

#[test]
fn a_known_read_of_the_settings_takes_the_grant_route() {
    let lead = Lead::new("wpo-settings-read");
    lead.assert_grant_route(
        lead.tmp.path(),
        &[
            "cat .claude/settings.json 2>/dev/null",
            "grep -n ask .claude/settings.local.json 2>&1",
            "grep -n \"git checkout\" .claude/settings.json",
            "grep -n install .claude/settings.json",
            "grep -n x .claude/settings.json | tail -2",
            "cat .claude/settings.json | head -3 | wc -l",
            "ls .claude/settings.json; diff .claude/settings.json b",
            "git show origin/dev:.claude/settings.json | grep -n ask",
            "git show HEAD:.claude/settings.json | jq '.permissions.ask | length > 0'",
            "git -c core.pager=cat log -1 -- .claude/settings.json",
            "git --no-pager show HEAD:.claude/settings.json",
            "git -P show HEAD:.claude/settings.json",
        ],
    );
}

#[test]
fn a_settings_read_is_judged_by_its_command_not_its_description() {
    let lead = Lead::new("wpo-settings-description");
    let input = json!({
        "command": "cat .claude/settings.json",
        "description": "Check which ask rules apply to push",
    });
    let verdict = lead.ask_as(WORKER, lead.tmp.path(), "Bash", input);
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_file_tool_aimed_at_the_settings_has_no_grant_route() {
    let lead = Lead::new("wpo-settings-file-tool");
    for (tool, input) in [
        (
            "Edit",
            json!({"file_path": SETTINGS, "old_string": "a", "new_string": "b"}),
        ),
        ("Write", json!({"file_path": SETTINGS, "content": "{}"})),
        (
            "Write",
            json!({"file_path": "/r/.claude/settings.local.json", "content": "{}"}),
        ),
        (
            "NotebookEdit",
            json!({"notebook_path": SETTINGS, "new_source": "x"}),
        ),
    ] {
        let verdict = lead.ask_as(WORKER, lead.tmp.path(), tool, input);
        assert_eq!(verdict.behavior, "deny", "tool: {tool}");
        assert!(verdict.message.contains(NO_ROUTE), "tool: {tool}");
    }
    assert_eq!(lead.requests(), 0);
}

#[test]
fn a_file_tool_whose_input_names_a_merge_has_no_grant_route() {
    let lead = Lead::new("wpo-merge-file-tool");
    for (tool, input) in [
        (
            "Write",
            json!({"file_path": "/outside/run.sh", "content": "gh pr merge 5 --squash\n"}),
        ),
        (
            "Edit",
            json!({"file_path": "/outside/a.md", "old_string": "a", "new_string": "see size-waiver"}),
        ),
    ] {
        let verdict = lead.ask_as(WORKER, lead.tmp.path(), tool, input);
        assert_eq!(verdict.behavior, "deny", "tool: {tool}");
        assert!(verdict.message.contains(NO_ROUTE), "tool: {tool}");
    }
    assert_eq!(lead.requests(), 0);
}

#[test]
fn a_file_tool_that_only_mentions_the_settings_or_a_secret_takes_the_grant_route() {
    let lead = Lead::new("wpo-file-tool-mention");
    for (tool, input) in [
        ("Read", json!({"file_path": SETTINGS})),
        (
            "Edit",
            json!({"file_path": "/r/a.md", "old_string": "a", "new_string": "see .claude/settings.json"}),
        ),
        (
            "Edit",
            json!({"file_path": "/r/scripts/secrets.mjs", "old_string": "a", "new_string": "op run"}),
        ),
    ] {
        let verdict = lead.ask_as(WORKER, lead.tmp.path(), tool, input);
        assert!(
            !verdict.id().is_empty(),
            "tool: {tool}: {}",
            verdict.message
        );
    }
}

#[test]
fn a_tool_that_is_no_shell_or_file_tool_takes_the_grant_route_whatever_it_names() {
    let lead = Lead::new("wpo-other-tool");
    let input = json!({"url": "https://example.com/gh pr merge 5", "prompt": "size-waiver"});
    let verdict = lead.ask_as(WORKER, lead.tmp.path(), "WebFetch", input);
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}
