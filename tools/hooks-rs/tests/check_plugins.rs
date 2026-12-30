mod common;

use common::{git, hook, is_the_template, run, write, Output, TempDir};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const MARKETPLACE: &str = ".claude-plugin/marketplace.json";
const MANIFEST: &str = "plugins/core/.claude-plugin/plugin.json";
const SKILL: &str = "plugins/core/skills/pr-description/SKILL.md";
const NAMED: &str = "---\nname: pr-description\n---\nbody\n";
const LINK: &str = "plugins/core/skills/pr-description/RULES.md";
const SHIPPED: &str = ".claude-plugin/shipped.txt";

fn manifest(version: &str) -> String {
    format!("{{\"name\": \"core\", \"version\": \"{version}\"}}")
}

/// A repository whose first commit holds one valid plugin, with a link to a file outside it.
struct Repo(TempDir);

impl Repo {
    fn empty(name: &str) -> Repo {
        let repo = Repo(TempDir::new(name));
        git(repo.0.path(), &["init", "-q", "r"]);
        repo
    }

    fn new(name: &str) -> Repo {
        let repo = Repo::empty(name);
        repo.write(
            MARKETPLACE,
            r#"{"plugins": [{"name": "core", "source": "./plugins/core"}]}"#,
        );
        repo.write(MANIFEST, &manifest("1.2.0"));
        repo.write(SHIPPED, "core/skills/pr-description\n");
        repo.write(SKILL, NAMED);
        repo.write("shared/RULES.md", "rules\n");
        symlink("../../../../shared/RULES.md", repo.dir().join(LINK)).expect("link the rules");
        repo.commit();
        repo
    }

    fn dir(&self) -> PathBuf {
        self.0.path().join("r")
    }

    fn write(&self, path: &str, text: &str) {
        write(&self.dir().join(path), text);
    }

    fn commit(&self) {
        git(&self.dir(), &["add", "-A"]);
        git(&self.dir(), &["commit", "-qm", "next", "--allow-empty"]);
    }

    fn check(&self, base: &str) -> Output {
        // Empty reads as unset.
        self.check_with_id(base, "")
    }

    /// `check` as CI runs it, in the repository of this id.
    fn check_with_id(&self, base: &str, id: &str) -> Output {
        run(
            hook("check-plugins")
                .args([base, "HEAD"])
                .env("GITHUB_REPOSITORY_ID", id)
                .current_dir(self.dir()),
            "",
        )
    }

    /// Commit what was written and assert that the check fails with `problem`.
    fn fails_with(&self, problem: &str) {
        self.commit();
        let out = self.check("HEAD^1");
        assert_eq!(out.code, 1, "{problem}: {}", out.text());
        assert!(out.stderr.contains(problem), "{problem}: {}", out.stderr);
    }

    fn passes(&self, case: &str) {
        self.commit();
        let out = self.check("HEAD^1");
        assert_eq!(out.code, 0, "{case}: {}", out.stderr);
    }
}

#[test]
fn this_repository_passes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = run(
        hook("check-plugins")
            .args(["HEAD", "HEAD"])
            .current_dir(root),
        "",
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
}

const SEARCH_FAILED: &str = "check-plugins: the search for AGENTS.md sections failed";

/// A clean repository passes whether its sections were searched or not: a search made to fail
/// shows that it ran.
#[test]
fn this_repository_has_its_agents_md_sections_searched() {
    if !is_the_template() {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = run(
        hook("check-plugins")
            .args(["HEAD", "HEAD"])
            // The id of the `limits-for` line: a clone's origin may not name this repository.
            .env("GITHUB_REPOSITORY_ID", "1247438094")
            // Only `git grep` reads this key.
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "grep.threads")
            .env("GIT_CONFIG_VALUE_0", "x")
            .current_dir(root),
        "",
    );
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains(SEARCH_FAILED), "{}", out.stderr);
}

#[test]
fn passes_a_new_plugin_and_a_change_outside_it() {
    let repo = Repo::new("plugins-new");
    let out = repo.check("HEAD");
    assert_eq!(out.code, 0, "{}", out.stderr);
    repo.write("README.md", "text\n");
    repo.passes("a file outside the plugin");
}

#[test]
fn guards_may_hold_a_pin_a_hooks_file_and_its_setup_script() {
    let repo = Repo::new("plugins-guards");
    repo.write(
        "plugins/guards/.claude-plugin/plugin.json",
        r#"{"name": "guards", "version": "1.0.0"}"#,
    );
    repo.write("plugins/guards/PIN", "v1.0.0\n");
    repo.write("plugins/guards/hooks/hooks.json", "{}\n");
    repo.write("plugins/guards/scripts/claude-hooks-setup", "#!/bin/sh\n");
    repo.write(SHIPPED, "core/skills/pr-description\nheld guards\n");
    repo.passes("a pin, a hooks file and a setup script in guards");
    repo.write("plugins/guards/scripts/other", "#!/bin/sh\n");
    repo.fails_with("plugins/guards/scripts/other is outside what a plugin may hold");
    repo.write("plugins/guards/bin/claude-hooks-setup", "#!/bin/sh\n");
    repo.fails_with("plugins/guards/bin/claude-hooks-setup is outside what a plugin may hold");
}

#[test]
fn refuses_a_setup_script_in_a_plugin_other_than_guards() {
    let repo = Repo::new("plugins-setup-core");
    repo.write("plugins/core/scripts/claude-hooks-setup", "#!/bin/sh\n");
    repo.fails_with("plugins/core/scripts/claude-hooks-setup is outside what a plugin may hold");
}

#[test]
fn refuses_a_hooks_file_in_a_plugin_other_than_guards() {
    let repo = Repo::new("plugins-hooks-core");
    repo.write("plugins/core/hooks/hooks.json", "{}\n");
    repo.fails_with("plugins/core/hooks/hooks.json is outside what a plugin may hold");
}

#[test]
fn refuses_a_pin_in_a_plugin_other_than_guards() {
    let repo = Repo::new("plugins-pin-core");
    repo.write("plugins/core/PIN", "v1.0.0\n");
    repo.fails_with("plugins/core/PIN is outside what a plugin may hold");
}

#[test]
fn only_guards_may_hold_markdown_pages() {
    let repo = Repo::new("plugins-docs");
    repo.write(
        "plugins/guards/.claude-plugin/plugin.json",
        r#"{"name": "guards", "version": "1.0.0"}"#,
    );
    repo.write("plugins/guards/docs/commands/page.md", "text\n");
    repo.write(SHIPPED, "core/skills/pr-description\nheld guards\n");
    repo.passes("a page in guards");
    repo.write("plugins/guards/docs/run.sh", "#!/bin/sh\n");
    repo.write("plugins/core/docs/page.md", "text\n");
    repo.fails_with("plugins/guards/docs/run.sh is outside what a plugin may hold");
    repo.fails_with("plugins/core/docs/page.md is outside what a plugin may hold");
}

#[test]
fn guards_may_hold_its_pages_and_the_worker_templates() {
    let repo = Repo::new("plugins-guards-pages");
    repo.write(
        "plugins/guards/.claude-plugin/plugin.json",
        r#"{"name": "guards", "version": "1.0.0"}"#,
    );
    repo.write("plugins/guards/docs/README.md", "text\n");
    repo.write("plugins/guards/docs/commands/verify.md", "text\n");
    repo.write("plugins/guards/worker/lead-settings.json", "{}\n");
    repo.write("plugins/guards/worker/worker-prompt.md", "text\n");
    repo.write("plugins/guards/worker/worker-settings.json", "{}\n");
    repo.write("plugins/guards/worker/workers.tmux.conf", "\n");
    repo.write(SHIPPED, "core/skills/pr-description\nheld guards\n");
    repo.passes("pages and worker templates in guards");
    repo.write("plugins/guards/docs/run.sh", "#!/bin/sh\n");
    repo.fails_with("plugins/guards/docs/run.sh is outside what a plugin may hold");
    repo.write("plugins/guards/worker/mcp.json", "{}\n");
    repo.fails_with("plugins/guards/worker/mcp.json is outside what a plugin may hold");
    repo.write("plugins/core/docs/README.md", "text\n");
    repo.fails_with("plugins/core/docs/README.md is outside what a plugin may hold");
    repo.write("plugins/core/worker/worker-prompt.md", "text\n");
    repo.fails_with("plugins/core/worker/worker-prompt.md is outside what a plugin may hold");
}

#[test]
fn only_the_lead_board_may_hold_a_mods_files() {
    let repo = Repo::new("plugins-mod");
    let files = [
        "hooks/hooks.json",
        "hooks/register.tsx",
        "test/lead-board.test.tsx",
        "tsconfig.json",
        ".gitignore",
    ];
    repo.write(
        "plugins/lead-board/.claude-plugin/plugin.json",
        r#"{"name": "lead-board", "version": "0.1.0"}"#,
    );
    for file in files {
        repo.write(&format!("plugins/lead-board/{file}"), "{}\n");
    }
    repo.write(SHIPPED, "core/skills/pr-description\nheld lead-board\n");
    repo.passes("the mod's files in lead-board");
    for file in files {
        repo.write(&format!("plugins/core/{file}"), "{}\n");
        repo.fails_with(&format!(
            "plugins/core/{file} is outside what a plugin may hold"
        ));
    }
}

/// A repository holding a second plugin, `other`, that the shipped list holds back.
fn with_held_plugin(name: &str) -> Repo {
    let repo = Repo::new(name);
    repo.write(
        "plugins/other/.claude-plugin/plugin.json",
        r#"{"name": "other", "version": "0.1.0"}"#,
    );
    repo.write(SHIPPED, "core/skills/pr-description\nheld other\n");
    repo
}

#[test]
fn a_skill_or_agent_may_not_exist_twice() {
    let repo = Repo::new("plugins-twice-local");
    repo.write(".claude/skills/pr-description/SKILL.md", NAMED);
    repo.fails_with(
        "the skill pr-description exists twice: .claude/skills/pr-description/SKILL.md and \
         plugins/core/skills/pr-description/SKILL.md",
    );

    let repo = with_held_plugin("plugins-twice-plugins");
    repo.write(
        SHIPPED,
        "core/skills/pr-description\nother/skills/pr-description\nheld other\n",
    );
    repo.write("plugins/other/skills/pr-description/SKILL.md", NAMED);
    repo.fails_with("the skill pr-description exists twice");

    let repo = Repo::new("plugins-twice-agent");
    repo.write(SHIPPED, "core/skills/pr-description\ncore/agents/pruner\n");
    repo.write("plugins/core/agents/pruner.md", "---\nname: pruner\n---\n");
    repo.write(".claude/agents/sub/pruner.md", "---\nname: pruner\n---\n");
    repo.write(MANIFEST, &manifest("1.3.0"));
    repo.fails_with("the agent pruner exists twice");
}

#[test]
fn a_skill_and_an_agent_may_share_a_name() {
    let repo = Repo::new("plugins-two-kinds");
    repo.write(
        SHIPPED,
        "core/skills/pr-description\ncore/agents/pr-description\n",
    );
    repo.write("plugins/core/agents/pr-description.md", NAMED);
    repo.write(MANIFEST, &manifest("1.2.1"));
    repo.passes("a skill and an agent of one name");
}

#[test]
fn a_shipped_line_needs_its_file() {
    let repo = Repo::new("plugins-shipped-file");
    repo.write(SHIPPED, "core/skills/pr-description\ncore/agents/ghost\n");
    repo.fails_with("lists core/agents/ghost, which has no plugins/core/agents/ghost.md");
}

#[test]
fn a_shipped_skill_line_needs_its_skill_file() {
    let repo = Repo::new("plugins-shipped-skill");
    repo.write(SHIPPED, "core/skills/pr-description\ncore/skills/ghost\n");
    repo.fails_with("lists core/skills/ghost, which has no plugins/core/skills/ghost/SKILL.md");
}

#[test]
fn a_held_plugin_needs_no_marketplace_entry() {
    with_held_plugin("plugins-held").passes("a held plugin");
}

#[test]
fn a_held_plugin_may_not_be_listed() {
    let repo = with_held_plugin("plugins-held-listed");
    repo.write(
        MARKETPLACE,
        r#"{"plugins": [{"name": "core", "source": "./plugins/core"}, {"name": "other", "source": "./plugins/other"}]}"#,
    );
    repo.fails_with("plugins/other is held");
}

#[test]
fn a_held_plugin_still_refuses_what_may_not_ship() {
    let repo = with_held_plugin("plugins-held-never");
    repo.write(
        "plugins/other/skills/wiz/SKILL.md",
        "---\nname: wiz\n---\nbody\n",
    );
    repo.fails_with("wiz must never ship");
}

#[test]
fn a_changed_plugin_must_raise_its_version() {
    let stale = "plugins/core changed: raise its version above 1.2.0";
    let rows = [
        ("own-file", SKILL, "---\nname: pr-description\n---\nnew\n"),
        ("link-target", "shared/RULES.md", "new rules\n"),
        ("added-file", "plugins/core/README.md", "text\n"),
    ];
    for (case, path, text) in rows {
        let repo = Repo::new(&format!("plugins-bump-{case}"));
        repo.write(path, text);
        repo.fails_with(stale);
        repo.write(MANIFEST, &manifest("1.10.0"));
        repo.commit();
        let out = repo.check("HEAD~2");
        assert_eq!(out.code, 0, "{case}: {}", out.stderr);
    }
    let repo = Repo::new("plugins-lower");
    repo.write(MANIFEST, &manifest("1.1.9"));
    repo.fails_with(stale);
}

// The pages under a plugin's `docs/` are read from the checkout, never loaded, so a change to them
// needs no new version: the Hooks workflow and verify leave them out for the same reason.
#[test]
fn a_change_to_the_guards_pages_alone_needs_no_new_version() {
    let repo = Repo::new("plugins-bump-pages");
    repo.write(
        "plugins/guards/.claude-plugin/plugin.json",
        r#"{"name": "guards", "version": "1.0.0"}"#,
    );
    repo.write("plugins/guards/docs/README.md", "text\n");
    repo.write("plugins/guards/worker/worker-prompt.md", "text\n");
    repo.write(SHIPPED, "core/skills/pr-description\nheld guards\n");
    repo.commit();
    repo.write("plugins/guards/docs/README.md", "new text\n");
    repo.passes("a change to the pages alone");
    repo.write("plugins/guards/docs/README.md", "newer text\n");
    repo.write("plugins/guards/worker/worker-prompt.md", "new text\n");
    repo.fails_with("plugins/guards changed: raise its version above 1.0.0");
}

// The post-merge job runs the check on a merged commit against its parent: an equal version fails
// and names the plugin, a commit outside every plugin passes. Deliberately repeats the rows above:
// it is the named proof of that job's contract.
#[test]
fn a_merged_commit_that_keeps_the_version_names_the_plugin() {
    let repo = Repo::new("plugins-merged-equal");
    repo.write(MANIFEST, &manifest("1.2.0"));
    repo.write("plugins/core/README.md", "released twice\n");
    repo.fails_with("plugins/core changed: raise its version above 1.2.0");

    let outside = Repo::new("plugins-merged-outside");
    outside.write("shared/OTHER.md", "no plugin touched\n");
    outside.passes("a merged commit that touches no plugin");
}

// The second of two branches that raise a plugin to one version: its change is what the base tip
// does not hold, under a version the tip already has.
#[test]
fn a_version_the_base_already_released_is_refused() {
    let repo = Repo::new("plugins-taken");
    git(&repo.dir(), &["branch", "start"]);
    repo.write(MANIFEST, &manifest("1.3.0"));
    repo.write("plugins/core/README.md", "first\n");
    repo.commit();
    git(&repo.dir(), &["branch", "tip"]);
    repo.write(SKILL, "---\nname: pr-description\n---\nsecond\n");
    repo.commit();
    let out = repo.check("start");
    assert_eq!(out.code, 0, "against the merge base: {}", out.stderr);
    let out = repo.check("tip");
    assert_eq!(out.code, 1, "against the base tip: {}", out.text());
}

#[test]
fn refuses_what_may_not_ship() {
    let skill = |name: &str| {
        (
            format!("plugins/core/skills/{name}/SKILL.md"),
            format!("---\nname: {name}\n---\n"),
        )
    };
    for name in [
        "backfill-issues",
        "daily-note",
        "fix-sonar",
        "fix-wiz",
        "to-epic",
        "to-issues",
        "wiz",
    ] {
        let repo = Repo::new(&format!("plugins-never-{name}"));
        let (path, text) = skill(name);
        repo.write(&path, &text);
        repo.fails_with(&format!("{name} must never ship in a plugin"));
        let agent = Repo::new(&format!("plugins-never-agent-{name}"));
        agent.write(&format!("plugins/core/agents/{name}.md"), &text);
        agent.fails_with(&format!("{name} must never ship in a plugin"));
    }
    let (unlisted, text) = skill("unlisted");
    let rows = [
        (
            unlisted.as_str(),
            text.as_str(),
            "is not in the shipped list",
        ),
        (
            SKILL,
            "---\nname: wiz\n---\n",
            "must name itself pr-description",
        ),
        ("plugins/core/skills/pr-description/more/SKILL.txt", "x", ""),
        (
            "plugins/core/commands/go.md",
            "x",
            "is outside what a plugin may hold",
        ),
        (
            "plugins/core/SKILL.md",
            "x",
            "is outside what a plugin may hold",
        ),
        (
            "plugins/core/skills/pr-ci-review/REVIEW.md",
            "x",
            "has no plugins/core/skills/pr-ci-review/SKILL.md",
        ),
        ("plugins/stray.md", "x", "belongs to no plugin"),
        (
            "plugins/other/README.md",
            "x",
            "plugins/other is not listed",
        ),
        (
            MANIFEST,
            r#"{"name": "core", "version": "1.3.0", "skills": "./elsewhere"}"#,
            "the key skills is not allowed",
        ),
        (
            MANIFEST,
            r#"{"name": "core"}"#,
            "needs a version of the form X.Y.Z",
        ),
        (
            MANIFEST,
            r#"{"name": "kore", "version": "1.3.0"}"#,
            "must name the plugin core",
        ),
        (
            MARKETPLACE,
            r#"{"plugins": [{"name": "core", "source": "./.claude"}]}"#,
            "the source of core must be ./plugins/core",
        ),
        (
            MARKETPLACE,
            r#"{"plugins": [{"name": "core", "source": "./plugins/core", "agents": "./x"}]}"#,
            "the key agents is not allowed",
        ),
        (
            MARKETPLACE,
            r#"{"plugins": [{"name": "core", "source": "./plugins/core", "skills": ["./x"]}]}"#,
            "the key skills is not allowed",
        ),
        (
            MARKETPLACE,
            r#"{"metadata": {"pluginRoot": "./elsewhere"}, "plugins": [{"name": "core", "source": "./plugins/core"}]}"#,
            "the key metadata is not allowed",
        ),
        (
            MARKETPLACE,
            r#"{"plugins": []}"#,
            "plugins/core is not listed",
        ),
        (
            MARKETPLACE,
            r#"{"plugins": [{"name": "core", "source": {"source": "git-subdir", "url": "https://example.com/a.git"}}]}"#,
            "the source of core must be ./plugins/core",
        ),
        (
            MARKETPLACE,
            r#"{"plugins": [{"name": "core", "source": "./plugins/core"}, {"name": ""}]}"#,
            "an entry needs a name",
        ),
        (
            MARKETPLACE,
            r#"{"plugins": [{"name": "core", "source": "./plugins/core"}, {"name": "core", "source": "./plugins/core"}]}"#,
            "lists core twice",
        ),
    ];
    for (number, (path, text, problem)) in rows.into_iter().enumerate() {
        let repo = Repo::new(&format!("plugins-refuse-{number}"));
        repo.write(path, text);
        if problem.is_empty() {
            repo.write(MANIFEST, &manifest("1.3.0"));
            repo.passes(path);
        } else {
            repo.fails_with(problem);
        }
    }
}

#[test]
fn refuses_a_link_into_a_private_skill() {
    let repo = Repo::new("plugins-link-never");
    repo.write(".claude/skills/fix-wiz/WIZ.md", "private\n");
    fs::remove_file(repo.dir().join(LINK)).expect("unlink the rules");
    symlink(
        "../../../../.claude/skills/fix-wiz/WIZ.md",
        repo.dir().join(LINK),
    )
    .expect("link into the private skill");
    repo.fails_with("fix-wiz must never ship in a plugin");
}

#[test]
fn refuses_a_link_to_a_private_agent() {
    let repo = Repo::new("plugins-link-never-agent");
    repo.write(".claude/agents/to-issues.md", "private\n");
    fs::remove_file(repo.dir().join(LINK)).expect("unlink the rules");
    symlink(
        "../../../../.claude/agents/to-issues.md",
        repo.dir().join(LINK),
    )
    .expect("link to the private agent");
    repo.fails_with("to-issues must never ship in a plugin");
}

#[test]
fn a_change_to_one_plugin_does_not_demand_a_bump_of_another() {
    let repo = Repo::new("plugins-two");
    let other = "plugins/core2/.claude-plugin/plugin.json";
    repo.write(
        MARKETPLACE,
        r#"{"plugins": [{"name": "core", "source": "./plugins/core"}, {"name": "core2", "source": "./plugins/core2"}]}"#,
    );
    repo.write(other, r#"{"name": "core2", "version": "1.0.0"}"#);
    repo.commit();
    repo.write("plugins/core2/README.md", "text\n");
    repo.write(other, r#"{"name": "core2", "version": "1.0.1"}"#);
    repo.passes("core2 bumped, core untouched");
}

#[test]
fn passes_a_repository_that_removes_its_plugins_with_their_list() {
    let repo = Repo::new("plugins-pruned");
    for folder in [".claude-plugin", "plugins", "shared"] {
        fs::remove_dir_all(repo.dir().join(folder)).expect("prune");
    }
    repo.passes("an adopter's prune");
}

#[test]
fn refuses_a_link_that_could_ship_something_else() {
    let rows = [
        ("directory", LINK, "../../../../shared"),
        ("outside-the-repository", LINK, "../../../../../secret"),
        ("absolute", LINK, "/etc/hosts"),
        ("skill-file", SKILL, "../../../../shared/RULES.md"),
        (
            "skill-folder",
            "plugins/core/skills/linked",
            "../../../shared",
        ),
    ];
    for (case, path, target) in rows {
        let repo = Repo::new(&format!("plugins-link-{case}"));
        let _ = fs::remove_file(repo.dir().join(path));
        symlink(target, repo.dir().join(path)).expect("link");
        repo.fails_with(path);
    }
}

#[test]
fn the_shipped_list_is_read_from_head() {
    let repo = Repo::new("plugins-listed");
    repo.write(
        SHIPPED,
        "core/skills/pr-description\ncore/skills/added-later\n",
    );
    repo.write(
        "plugins/core/skills/added-later/SKILL.md",
        "---\nname: added-later\n---\n",
    );
    repo.write(MANIFEST, &manifest("1.3.0"));
    repo.passes("a skill this binary never heard of, listed at head");
}

#[test]
fn skips_a_repository_with_no_shipped_list() {
    let repo = Repo::empty("plugins-framework");
    repo.write("plugins/auth.ts", "export default {}\n");
    repo.write("plugins/auth/index.ts", "export default {}\n");
    repo.commit();
    let out = repo.check("HEAD");
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn removing_the_shipped_list_does_not_turn_the_check_off() {
    let repo = Repo::new("plugins-unlisted");
    fs::remove_file(repo.dir().join(SHIPPED)).expect("remove the list");
    repo.fails_with("is not in the shipped list");
}

#[test]
fn passes_the_commit_that_introduces_the_first_plugin() {
    let repo = Repo::empty("plugins-first");
    repo.write("README.md", "text\n");
    repo.commit();
    repo.write(
        MARKETPLACE,
        r#"{"plugins": [{"name": "core", "source": "./plugins/core"}]}"#,
    );
    repo.write(MANIFEST, &manifest("1.0.0"));
    repo.write(SHIPPED, "core/skills/pr-description\n");
    repo.write(SKILL, NAMED);
    repo.passes("a base with no plugin");
}

#[test]
fn refuses_a_listed_plugin_with_no_folder() {
    let repo = Repo::new("plugins-no-folder");
    repo.write(
        MARKETPLACE,
        r#"{"plugins": [{"name": "core", "source": "./plugins/core"}, {"name": "ghost", "source": "./plugins/ghost"}]}"#,
    );
    repo.fails_with("lists ghost, which has no folder");
}

#[test]
fn an_unresolvable_revision_fails_loudly() {
    let repo = Repo::new("plugins-bad-rev");
    let out = repo.check("no-such-revision");
    assert_ne!(out.code, 0, "{}", out.text());
}

#[test]
fn wrong_argument_count_is_a_usage_error() {
    let repo = Repo::new("plugins-usage");
    let out = run(hook("check-plugins").current_dir(repo.dir()), "");
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains("usage:"), "{}", out.stderr);
}

#[test]
fn check_agent_config_runs_it() {
    let repo = Repo::new("plugins-agent-config");
    repo.write("plugins/core/README.md", "text\n");
    repo.commit();
    let out = run(
        hook("check-agent-config")
            .args(["HEAD^1", "HEAD"])
            .current_dir(repo.dir()),
        "",
    );
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(
        out.stderr
            .contains("check-agent-config: plugins/core changed"),
        "{}",
        out.stderr
    );
}

const AGENT: &str = "plugins/core/agents/reader.md";

/// The shipped list of `Repo::new`, with `limits` below it.
fn limited(limits: &str) -> String {
    format!("core/skills/pr-description\ncore/agents/reader\n{limits}")
}

/// A skill of 80 bytes and an agent of 43, described in 9 and 8, and a page of 6.
fn sized(name: &str, limits: &str) -> Repo {
    let repo = Repo::new(name);
    let front = "---\nname: pr-description\ndescription: Writes it\n---\n";
    repo.write(SKILL, &format!("{front}{}", "b".repeat(80 - front.len())));
    repo.write(AGENT, "---\nname: reader\ndescription: Reads it\n---\n");
    repo.write("AGENTS.md", "rules\n");
    repo.write(SHIPPED, &limited(limits));
    repo.commit();
    repo
}

#[test]
fn passes_files_at_their_limits() {
    let limits = "limit 80 skill\nlimit 43 agent\nlimit 9 description\nlimit 6 AGENTS.md\n";
    let out = sized("limits-at", limits).check("HEAD");
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn names_each_file_over_its_limit_with_its_size_and_the_limit() {
    let limits = "limit 79 skill\nlimit 42 agent\nlimit 7 description\nlimit 5 AGENTS.md\n";
    let out = sized("limits-over", limits).check("HEAD");
    assert_eq!(out.code, 1, "{}", out.text());
    for problem in [
        format!("{SKILL} is 80 bytes, over its limit of 79"),
        format!("{AGENT} is 43 bytes, over its limit of 42"),
        format!("the description of {SKILL} is 9 bytes, over its limit of 7"),
        format!("the description of {AGENT} is 8 bytes, over its limit of 7"),
        "AGENTS.md is 6 bytes, over its limit of 5".to_owned(),
    ] {
        assert!(out.stderr.contains(&problem), "{problem}: {}", out.stderr);
    }
    let advice = "shorten it, or raise the limit and say why in the PR";
    assert!(out.stderr.contains(advice), "{}", out.stderr);
}

#[test]
fn a_files_own_limit_replaces_its_kinds() {
    let repo = sized("limits-own", &format!("limit 10 skill\nlimit 80 {SKILL}\n"));
    let out = repo.check("HEAD");
    assert_eq!(out.code, 0, "{}", out.stderr);
    repo.write(
        SHIPPED,
        &limited(&format!("limit 90 skill\nlimit 79 {SKILL}\n")),
    );
    repo.fails_with(&format!("{SKILL} is 80 bytes, over its limit of 79"));
}

#[test]
fn refuses_a_limit_on_no_file_and_a_line_it_cannot_read() {
    let repo = sized("limits-bad", "");
    repo.write(SHIPPED, &limited("limit 80 GONE.md\n"));
    repo.fails_with("a limit names GONE.md, which is no file");
    repo.write(SHIPPED, &limited("limit many skill\n"));
    repo.fails_with("`limit many skill`: many is not a number of bytes");
    repo.write(SHIPPED, &limited("limits 80 skill\n"));
    repo.fails_with("`limits 80 skill` is neither");
}

#[test]
fn refuses_frontmatter_the_limit_cannot_measure() {
    let repo = sized("limits-description", "limit 90 description\n");
    let refused = |line: &str| format!("frontmatter line `{}` is not", line.escape_debug());
    let mut cases = vec![
        ("none", "name: reader", "needs a `description` line".into()),
        (
            "twice",
            "description: Reads\ndescription: Reads all of it",
            "has a second `description` line".into(),
        ),
    ];
    // Each case's frontmatter, then the line it is refused for.
    for (case, front, line) in [
        ("folded", "description: >\n  Reads it", "description: >"),
        ("continued", "description: Reads\n  it", "  it"),
        ("single", "description: 'Reads\nit'", "description: 'Reads"),
        ("lone", "description: \"\nit\"", "description: \""),
        (
            "escaped",
            "description: \"Reads \\\"\nit\"",
            "description: \"Reads \\\"",
        ),
        (
            "comment",
            "description: \"Reads it\" # why",
            "description: \"Reads it\" # why",
        ),
        (
            "tag",
            "description: !!str \"Reads\nit\"",
            "description: !!str \"Reads",
        ),
        (
            "anchor",
            "description: &d \"Reads\nit\"",
            "description: &d \"Reads",
        ),
        ("alias", "description: *d", "description: *d"),
        (
            "switch-in-quote",
            "argument-hint: \"x\ndisable-model-invocation: true\ny\"",
            "argument-hint: \"x",
        ),
        (
            "dashes",
            "description: Reads --- it",
            "description: Reads --- it",
        ),
        (
            "return",
            "# x\rdescription: Reads all of it",
            "# x\rdescription: Reads all of it",
        ),
        (
            "indented",
            "  description: Reads it",
            "  description: Reads it",
        ),
        ("list", "tools:\n  - Read", "tools:"),
        (
            "doubled",
            "description: 'Reads ''\nit: x'",
            "description: 'Reads ''",
        ),
        ("no-key", ": Reads", ": Reads"),
        ("commented-dashes", "# ---\ndescription: Reads it", "# ---"),
        ("block", "description: |\n  Reads it", "description: |"),
    ] {
        cases.push((case, front, refused(line)));
    }
    for (case, front, _) in &cases {
        let path = format!(".claude/agents/{case}.md");
        repo.write(&path, &format!("---\n{front}\n---\n"));
    }
    repo.write(
        ".claude/skills/when/SKILL.md",
        "---\ndescription: Reads it\nwhen_to_use: Always\n---\n",
    );
    repo.commit();
    let out = repo.check("HEAD");
    for (case, _, said) in &cases {
        let problem = format!(".claude/agents/{case}.md: {said}");
        assert!(out.stderr.contains(&problem), "{problem}: {}", out.text());
    }
    for said in [
        ".claude/skills/when/SKILL.md: has `when_to_use`",
        "no inner quote, `\\` or comment after it",
    ] {
        assert!(out.stderr.contains(said), "{said}: {}", out.stderr);
    }
}

#[test]
fn measures_each_description_form_the_repository_uses() {
    let repo = sized("limits-forms", "limit 90 description\n");
    for (case, text) in [
        (
            "plain",
            "---\n# A comment\n\ndescription: The one of pr-ci-review: it's here\nmaxTurns: 3\n\
             allowed-tools: Bash(git *), Read\nargument-hint: \"[e.g. 'x']\"\n---\n",
        ),
        ("quoted", "---\ndescription: \"Reads it\"\n---\n"),
        ("single-quoted", "---\ndescription: 'Reads it'\n---\n"),
        ("crlf", "---\r\ndescription: Reads it\r\n---\r\n"),
    ] {
        repo.write(&format!(".claude/agents/{case}.md"), text);
    }
    repo.commit();
    let out = repo.check("HEAD");
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn measures_the_value_alone_and_keeps_its_limit_for_an_inexact_switch() {
    let repo = sized("limits-exact", "limit 10 description\n");
    repo.write(
        AGENT,
        "---\nname: reader\ndescription:  \"Reads it\" \n---\n",
    );
    let cases = [("off", "false"), ("padded", "true ")];
    for (case, value) in cases {
        let front = format!("disable-model-invocation: {value}\ndescription: Reads all of it");
        let path = format!(".claude/skills/{case}/SKILL.md");
        repo.write(&path, &format!("---\n{front}\n---\n"));
    }
    repo.commit();
    let out = repo.check("HEAD");
    for (case, _) in cases {
        let problem = format!("{case}/SKILL.md is 15 bytes, over its limit of 10");
        assert!(out.stderr.contains(&problem), "{problem}: {}", out.text());
    }
    assert!(!out.stderr.contains(AGENT), "{}", out.stderr);
}

#[test]
fn refuses_a_file_with_no_frontmatter_to_read_a_description_from() {
    let repo = sized("limits-no-frontmatter", "limit 90 description\n");
    repo.write(".claude/agents/plain.md", "plain\n");
    repo.commit();
    let out = repo.check("HEAD");
    let problem = ".claude/agents/plain.md: has no frontmatter to read a description from";
    assert!(out.stderr.contains(problem), "{}", out.text());
}

#[test]
fn caps_each_skill_and_agent_of_claude() {
    let repo = sized("limits-claude", "limit 19 skill\nlimit 20 agent\n");
    repo.write(".claude/skills/local/SKILL.md", "---\nname: local\n---\n");
    repo.write(".claude/agents/sub/helper.md", "---\nname: helper\n---\n");
    repo.commit();
    let out = repo.check("HEAD");
    for problem in [
        ".claude/skills/local/SKILL.md is 20 bytes, over its limit of 19",
        ".claude/agents/sub/helper.md is 21 bytes, over its limit of 20",
    ] {
        assert!(out.stderr.contains(problem), "{problem}: {}", out.text());
    }
}

#[test]
fn refuses_a_second_repository_the_limits_are_held_to() {
    let limits = "limits-for Owner/name 7\nlimits-for other/name 8\nlimit 80 skill\n";
    let out = sized("limits-for-twice", limits).check("HEAD");
    assert_eq!(out.code, 1, "{}", out.text());
    let problem = "there is a second `limits-for` line";
    assert!(out.stderr.contains(problem), "{}", out.stderr);
}

#[test]
fn prints_no_path_that_starts_a_log_command() {
    let repo = sized("limits-escaped", "limit 90 description\n");
    repo.write(".claude/agents/a\n::error::b.md", "plain\n");
    repo.commit();
    let out = repo.check("HEAD");
    assert!(out.stderr.contains(r"a\n::error::b.md"), "{}", out.text());
    let command = out.stderr.lines().any(|line| line.starts_with("::"));
    assert!(!command, "{}", out.stderr);
}

#[test]
fn only_a_skill_the_user_alone_invokes_has_no_description_limit() {
    let repo = sized("limits-hidden", "limit 9 description\n");
    let front = "disable-model-invocation: true\nwhen_to_use: Always\ndescription: Reads all of it";
    repo.write(SKILL, &format!("---\nname: pr-description\n{front}\n---\n"));
    repo.write(AGENT, &format!("---\nname: reader\n{front}\n---\n"));
    repo.commit();
    let out = repo.check("HEAD");
    let problem = format!("the description of {AGENT} is 15 bytes, over its limit of 9");
    assert!(out.stderr.contains(&problem), "{}", out.text());
    assert!(!out.stderr.contains(SKILL), "{}", out.stderr);
}

#[test]
fn a_limit_may_name_a_file_under_an_agents_folder() {
    let limits = "limit 90 .claude/agents/local.md\nlimit 90 docs/agents/domain.md\n";
    let repo = sized("limits-agents-folder", limits);
    repo.write(".claude/agents/local.md", "---\nname: local\n---\n");
    repo.write("docs/agents/domain.md", "text\n");
    repo.commit();
    let out = repo.check("HEAD");
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn refuses_a_link_where_a_limit_applies() {
    let repo = sized("limits-link", "limit 6 AGENTS.md\n");
    repo.write("big.md", "more rules than the limit allows\n");
    fs::remove_file(repo.dir().join("AGENTS.md")).expect("remove the page");
    symlink("big.md", repo.dir().join("AGENTS.md")).expect("link the page");
    repo.fails_with("AGENTS.md is a link, which its limit cannot measure");
}

#[test]
fn refuses_a_link_where_a_kinds_limit_applies() {
    let repo = sized("limits-link-kind", "limit 90 skill\n");
    repo.write(".claude/skills/big.md", "text\n");
    let link = repo.dir().join(".claude/skills/local/SKILL.md");
    fs::create_dir_all(link.parent().expect("a folder")).expect("make the folder");
    symlink("../big.md", link).expect("link the skill");
    repo.fails_with(".claude/skills/local/SKILL.md is a link, which its limit cannot measure");
}

#[test]
fn passes_a_file_or_a_linked_agent_that_hides_no_folder() {
    let repo = sized("limits-no-folder", "limit 90 skill\n");
    repo.write("big.md", "text\n");
    repo.write(".claude/skills/notes.md", "text\n");
    let link = repo.dir().join(".claude/agents/local.md");
    fs::create_dir_all(link.parent().expect("a folder")).expect("make the folder");
    symlink("../../big.md", link).expect("link the agent");
    repo.passes("a regular file and a linked agent under a skill limit");
}

#[test]
fn prints_no_control_character_of_a_limit_line() {
    let repo = sized("limits-control", "");
    let lines = "limit 1\u{1b} skill\nlimit 5\r::error::x AGENTS.md\n";
    repo.write(SHIPPED, &limited(lines));
    repo.commit();
    let added = repo.check("HEAD^1");
    repo.write(SHIPPED, &limited(""));
    repo.commit();
    let gone = repo.check("HEAD^1");
    for (out, note) in [(added, "new line"), (gone, "is gone")] {
        assert!(out.stderr.contains(note), "{note}: {}", out.text());
        let raw = out.stderr.contains(['\u{1b}', '\r']);
        assert!(!raw, "{note}: {:?}", out.stderr);
    }
}

#[test]
fn reads_no_setting_below_the_frontmatter() {
    let repo = sized("limits-body", "limit 8 description\n");
    repo.write(
        SKILL,
        "---\nname: pr-description\ndescription: Writes it\n---\ndisable-model-invocation: true\n",
    );
    repo.commit();
    let out = repo.check("HEAD");
    let problem = format!("the description of {SKILL} is 9 bytes, over its limit of 8");
    assert!(out.stderr.contains(&problem), "{}", out.text());
}

#[test]
fn prints_each_limit_line_that_differs_from_the_base() {
    let repo = sized("limits-note", "limit 80 skill\nlimit 44 agent\n");
    repo.write(SHIPPED, &limited("limit 900 skill\n"));
    repo.commit();
    let out = repo.check("HEAD^1");
    assert_eq!(out.code, 0, "{}", out.stderr);
    for note in [
        "the base's line `limit 80 skill` is gone",
        "the base's line `limit 44 agent` is gone",
        "new line `limit 900 skill`",
    ] {
        assert!(out.stderr.contains(note), "{note}: {}", out.stderr);
    }
}

#[test]
fn limits_for_a_repository_hold_in_it_alone() {
    let repo = sized("limits-for", "limits-for Owner/name 7\nlimit 5 AGENTS.md\n");
    let skipped = "size limits skipped: origin is not Owner/name";
    let out = repo.check("HEAD");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stderr.contains(skipped), "no origin: {}", out.stderr);
    git(&repo.dir(), &["remote", "add", "origin", "none"]);
    for url in [
        "https://github.com/other/name",
        "https://github.com/Owner/other",
    ] {
        git(&repo.dir(), &["remote", "set-url", "origin", url]);
        let out = repo.check("HEAD");
        assert_eq!(out.code, 0, "{url}: {}", out.stderr);
        assert!(out.stderr.contains(skipped), "{url}: {}", out.stderr);
    }
    for url in [
        "https://github.com/owner/name",
        "https://github.com/Owner/name.git",
        "git@github.com:Owner/name.git",
        "git@github.com:Owner/name",
        "ssh://git@github.com/Owner/name.git",
        "ssh://git@github.com/Owner/name/",
    ] {
        git(&repo.dir(), &["remote", "set-url", "origin", url]);
        let out = repo.check("HEAD");
        assert_eq!(out.code, 1, "{url}: {}", out.text());
    }

    let too_long = "AGENTS.md is 6 bytes, over its limit of 5";
    let disagrees = "`limits-for Owner/name 7`: origin and GITHUB_REPOSITORY_ID disagree";
    for (case, url, id, held, disagreement) in [
        ("renamed", "https://github.com/Owner/new", "7", true, true),
        ("a copy", "https://github.com/other/name", "8", false, false),
        ("itself", "https://github.com/Owner/name", "7", true, false),
        (
            "a wrong id",
            "https://github.com/Owner/name",
            "8",
            true,
            true,
        ),
    ] {
        git(&repo.dir(), &["remote", "set-url", "origin", url]);
        let out = repo.check_with_id("HEAD", id);
        let code = i32::from(held || disagreement);
        assert_eq!(out.code, code, "{case}: {}", out.text());
        assert_eq!(
            out.stderr.contains(too_long),
            held,
            "{case}: {}",
            out.stderr
        );
        assert_eq!(
            out.stderr.contains(skipped),
            !held,
            "{case}: {}",
            out.stderr
        );
        let said = out.stderr.contains(disagrees);
        assert_eq!(said, disagreement, "{case}: {}", out.stderr);
    }

    // With nothing over its limit, the disagreement alone fails the run.
    let limits = "limits-for Owner/name 7\nlimit 6 AGENTS.md\n";
    repo.write(SHIPPED, &limited(limits));
    repo.commit();
    let out = repo.check_with_id("HEAD", "8");
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains(disagrees), "{}", out.stderr);
    assert!(!out.stderr.contains("over its limit"), "{}", out.stderr);
}

#[test]
fn refuses_a_second_limit_line_for_a_kind_or_a_file() {
    let limits = "limit 80 skill\nlimit 90 skill\nlimit 6 AGENTS.md\nlimit 9 AGENTS.md\n";
    let out = sized("limits-second", limits).check("HEAD");
    assert_eq!(out.code, 1, "{}", out.text());
    for target in ["skill", "AGENTS.md"] {
        let problem = format!("there is a second limit line for {target}");
        assert!(out.stderr.contains(&problem), "{problem}: {}", out.stderr);
    }
}

#[test]
fn refuses_a_linked_skill_or_agent_folder() {
    for (case, limit, link) in [
        ("skill", "limit 90 skill\n", ".claude/skills/local"),
        ("skills", "limit 90 agent\n", ".claude/skills"),
        ("agents", "limit 90 description\n", ".claude/agents"),
        ("agents-sub", "limit 90 AGENTS.md\n", ".claude/agents/sub"),
        ("claude", "limit 90 skill\n", ".claude"),
    ] {
        let repo = sized(&format!("limits-linked-{case}"), limit);
        repo.write("elsewhere/SKILL.md", "text\n");
        let path = repo.dir().join(link);
        fs::create_dir_all(path.parent().expect("a folder")).expect("make the folder");
        symlink(repo.dir().join("elsewhere"), path).expect("link the folder");
        repo.fails_with(&format!(
            "{link} is a link or a submodule, which can hide files from their limits"
        ));
    }
}

#[test]
fn refuses_a_submodule_at_a_skill_or_agent_folder() {
    for (case, path) in [
        ("skill", ".claude/skills/local"),
        ("agent", ".claude/agents/sub.md"),
    ] {
        let repo = sized(&format!("limits-submodule-{case}"), "limit 90 skill\n");
        let folder = repo.dir().join(path);
        fs::create_dir_all(&folder).expect("make the folder");
        git(&folder, &["init", "-q"]);
        git(&folder, &["commit", "-qm", "one", "--allow-empty"]);
        repo.fails_with(&format!("{path} is a link or a submodule, which can hide"));
    }
}

#[test]
fn refuses_an_agents_md_section_init_does_not_write_in_this_repository_alone() {
    let repo = Repo::new("plugins-agents-md");
    let list = "core/skills/pr-description\nlimits-for Owner/name 7\n";
    repo.write(SHIPPED, list);
    let url = "https://github.com/Owner/name";
    git(&repo.dir(), &["remote", "add", "origin", url]);
    repo.write(SKILL, &format!("{NAMED}See `AGENTS.md` §Conventions.\n"));
    repo.write(MANIFEST, &manifest("1.3.0"));
    repo.passes("a section init writes");
    git(&repo.dir(), &["config", "color.grep", "always"]);
    let two = "See `AGENTS.md` §Conventions and `AGENTS.md` §Altitude.\n";
    repo.write(SKILL, &format!("{NAMED}{two}"));
    repo.write(MANIFEST, &manifest("1.4.0"));
    let said = format!(
        "check-plugins: {SKILL}:5: AGENTS.md §Altitude: `claude-hooks init` writes no such section"
    );
    repo.fails_with(&said);
    let below = run(
        hook("check-plugins")
            .args(["HEAD^1", "HEAD"])
            .env("GITHUB_REPOSITORY_ID", "")
            .current_dir(repo.dir().join("shared")),
        "",
    );
    assert!(below.stderr.contains(&said), "{}", below.text());
    // CI's id alone names this repository, as after a rename.
    let renamed = "https://github.com/Owner/new";
    git(&repo.dir(), &["remote", "set-url", "origin", renamed]);
    let out = repo.check_with_id("HEAD^1", "7");
    assert!(out.stderr.contains(&said), "{}", out.text());
    let other = "https://github.com/other/name";
    git(&repo.dir(), &["remote", "set-url", "origin", other]);
    let out = repo.check("HEAD^1");
    assert_eq!(out.code, 0, "another origin: {}", out.stderr);
}

/// A repository the `AGENTS.md` section search runs in, with no line for it to match.
fn searched(name: &str) -> Repo {
    let repo = Repo::new(name);
    let list = "core/skills/pr-description\nlimits-for Owner/name 7\n";
    repo.write(SHIPPED, list);
    let url = "https://github.com/Owner/name";
    git(&repo.dir(), &["remote", "add", "origin", url]);
    repo.commit();
    repo
}

#[test]
fn passes_when_no_line_of_a_plugin_names_a_section() {
    searched("plugins-agents-md-none").passes("a search that matches nothing");
}

#[test]
fn a_section_search_that_fails_fails_the_check_and_says_why() {
    let repo = searched("plugins-agents-md-failed");
    git(&repo.dir(), &["config", "grep.threads", "x"]);
    let out = repo.check("HEAD");
    assert_eq!(out.code, 1, "{}", out.text());
    assert!(out.stderr.contains(SEARCH_FAILED), "{}", out.stderr);
    assert!(out.stderr.contains("grep.threads"), "{}", out.stderr);
}

#[test]
fn reads_agents_md_references_from_head_not_the_checkout() {
    let repo = Repo::new("plugins-agents-md-head");
    let list = "core/skills/pr-description\nlimits-for Owner/name 7\n";
    repo.write(SHIPPED, list);
    let url = "https://github.com/Owner/name";
    git(&repo.dir(), &["remote", "add", "origin", url]);
    repo.commit();
    repo.write(SKILL, &format!("{NAMED}See `AGENTS.md` §Altitude.\n"));
    git(&repo.dir(), &["add", "-A"]);
    let out = repo.check("HEAD");
    assert_eq!(out.code, 0, "uncommitted: {}", out.stderr);
}

#[test]
fn an_agents_md_section_is_a_heading_named_by_its_first_word() {
    let repo = Repo::new("plugins-agents-md-heading");
    let list = "core/skills/pr-description\nlimits-for Owner/name 7\n";
    repo.write(SHIPPED, list);
    let url = "https://github.com/Owner/name";
    git(&repo.dir(), &["remote", "add", "origin", url]);
    let text = "See `AGENTS.md` §Testing, `AGENTS.md` §Git workflow and `AGENTS.md` §Convention.\n";
    // Only a path through a named folder is another file than the root's.
    let paths = "See `skeleton/AGENTS.md` §Role and `../../AGENTS.md` §Deploys.\n";
    // The first starts its line, where no character stands before the name.
    let starts = "AGENTS.md §Releases says so.\nSee ./AGENTS.md §Rollbacks.\n";
    repo.write(SKILL, &format!("{NAMED}{text}{paths}{starts}"));
    repo.write(MANIFEST, &manifest("1.3.0"));
    repo.commit();
    let out = repo.check("HEAD^1");
    assert!(out.stderr.contains("AGENTS.md §Releases"), "{}", out.text());
    assert!(
        out.stderr.contains("AGENTS.md §Rollbacks"),
        "{}",
        out.text()
    );
    assert!(out.stderr.contains("AGENTS.md §Deploys"), "{}", out.text());
    assert!(!out.stderr.contains("§Role"), "{}", out.stderr);
    assert!(out.stderr.contains("AGENTS.md §Testing"), "{}", out.text());
    assert!(
        out.stderr.contains("AGENTS.md §Convention:"),
        "{}",
        out.text()
    );
    assert!(!out.stderr.contains("AGENTS.md §Git"), "{}", out.stderr);
}

#[test]
fn deleting_the_limits_line_leaves_the_agents_md_check_on() {
    let repo = Repo::new("plugins-agents-md-base");
    let list = "core/skills/pr-description\n";
    repo.write(SHIPPED, &format!("{list}limits-for Owner/name 7\n"));
    let url = "https://github.com/Owner/name";
    git(&repo.dir(), &["remote", "add", "origin", url]);
    repo.commit();
    repo.write(SHIPPED, list);
    repo.write(SKILL, &format!("{NAMED}See `AGENTS.md` §Altitude.\n"));
    repo.write(MANIFEST, &manifest("1.3.0"));
    repo.commit();
    let out = repo.check("HEAD^1");
    assert!(out.stderr.contains("AGENTS.md §Altitude"), "{}", out.text());
}

#[test]
fn prints_no_control_character_of_a_file_naming_a_missing_section() {
    let repo = Repo::new("plugins-agents-md-raw");
    let list = "core/skills/pr-description\nlimits-for Owner/name 7\n";
    repo.write(SHIPPED, list);
    let url = "https://github.com/Owner/name";
    git(&repo.dir(), &["remote", "add", "origin", url]);
    let page = "plugins/core/skills/pr-description/a\u{1b}.md";
    repo.write(page, "See `AGENTS.md` §Altitude.\n");
    repo.write(MANIFEST, &manifest("1.3.0"));
    repo.commit();
    let out = repo.check("HEAD^1");
    let said = r"a\u{1b}.md:1: AGENTS.md §Altitude";
    assert!(out.stderr.contains(said), "{}", out.text());
    assert!(!out.stderr.contains('\u{1b}'), "{:?}", out.stderr);
}

#[test]
fn prints_no_control_character_of_a_skipped_or_unmatched_name() {
    for (case, limits, id, said) in [
        (
            "skipped",
            "limits-for Owner/\u{1b}name 7\nlimit 5 AGENTS.md\n",
            "",
            "size limits skipped",
        ),
        (
            "disagreeing",
            "limits-for Owner/\u{1b}name \u{1b}\nlimit 5 AGENTS.md\n",
            "8",
            "disagree",
        ),
        (
            "unmatched",
            "limit 5 GONE\u{1b}.md\n",
            "",
            "which is no file",
        ),
        (
            "second",
            "limit 5 GONE\u{1b}.md\nlimit 6 GONE\u{1b}.md\n",
            "",
            "a second limit line",
        ),
    ] {
        let repo = sized(&format!("limits-raw-{case}"), limits);
        // For the second case: its id is the line's, and origin is not its name.
        let id = if case == "disagreeing" { "\u{1b}" } else { id };
        let out = repo.check_with_id("HEAD", id);
        assert!(out.stderr.contains(said), "{case}: {}", out.text());
        assert!(!out.stderr.contains('\u{1b}'), "{case}: {:?}", out.stderr);
    }
}
