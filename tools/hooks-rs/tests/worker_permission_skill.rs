mod common;

use common::{git, run, verdict, write, Lead, Verdict, WORKER};
use serde_json::{json, Value};
use std::os::unix::fs::symlink;
use std::path::PathBuf;

const SKILL: &str = ".claude/skills/own";

/// Hold a main checkout with a skill and plugins, and a worker's worktree of it.
struct Skills {
    lead: Lead,
    main: PathBuf,
    tree: PathBuf,
}

impl Skills {
    fn new(test: &str) -> Skills {
        let lead = Lead::new(test);
        let main = lead.repo("repo", "main");
        write(&main.join(SKILL).join("SKILL.md"), "body\n");
        write(&main.join(SKILL).join("ref/NOTES.md"), "notes\n");
        write(&main.join(".claude/skills/two-part_2/SKILL.md"), "body\n");
        write(&main.join(".claude/skills/bare/notes.md"), "notes\n");
        write(&main.join("docs/copy/SKILL.md"), "other\n");
        write(&main.join("docs/copy/ref/NOTES.md"), "notes\n");
        for plugin in ["core", "review", "other"] {
            let dir = main.join("plugins").join(plugin);
            write(&dir.join(".claude-plugin/plugin.json"), "{}\n");
            write(&dir.join("skills/shared/SKILL.md"), "body\n");
        }
        git(&main, &["add", "."]);
        git(&main, &["commit", "-q", "-m", "skills"]);
        let tree = main.join(".worktrees/t");
        let path = tree.display().to_string();
        git(
            &main,
            &["worktree", "add", "-q", &path, "-b", "feature/issue-12"],
        );
        Skills { lead, main, tree }
    }

    fn ask(&self, input: Value) -> Verdict {
        self.ask_tool("Skill", input)
    }

    fn ask_tool(&self, tool: &str, input: Value) -> Verdict {
        let payload = json!({"cwd": self.tree, "tool_name": tool, "tool_input": input});
        let mut hook = self.lead.hook(WORKER);
        hook.env("CLAUDE_PROJECT_DIR", &self.tree)
            .env("AGENT_GIT_COMMON_DIR", self.main.join(".git"));
        verdict(&run(&mut hook, &payload.to_string()))
    }

    fn assert_allowed(&self, name: &str) {
        let verdict = self.ask(json!({"skill": name, "args": "ready to merge"}));
        assert_eq!(verdict.behavior, "allow", "{name:?}: {}", verdict.message);
    }

    fn assert_grant_route(&self, name: &str) {
        let verdict = self.ask(json!({"skill": name}));
        assert!(
            !verdict.id().is_empty(),
            "{name:?}: want a request, got {} {}",
            verdict.behavior,
            verdict.message
        );
    }
}

#[test]
fn a_skill_as_the_trunk_has_it_loads_with_no_grant() {
    let skills = Skills::new("wps-own");
    skills.assert_allowed("own");
    assert_eq!(skills.lead.requests(), 0);
}

#[test]
fn a_skill_name_with_a_hyphen_underscore_or_digit_needs_no_grant() {
    let skills = Skills::new("wps-chars");
    skills.assert_allowed("two-part_2");
}

#[test]
fn a_directory_with_no_skill_file_takes_the_grant_route() {
    Skills::new("wps-bare").assert_grant_route("bare");
}

#[test]
fn another_tool_that_names_a_skill_gets_no_allow() {
    let skills = Skills::new("wps-tool");
    let verdict = skills.ask_tool("mcp__x__run", json!({"skill": "own"}));
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}

#[test]
fn a_skill_with_a_changed_added_or_dropped_file_takes_the_grant_route() {
    let skills = Skills::new("wps-changed");
    let own = skills.tree.join(SKILL);
    write(&own.join("ref/NOTES.md"), "note!\n");
    skills.assert_grant_route("own");
    write(&own.join("ref/NOTES.md"), "notes\n");
    skills.assert_allowed("own");

    write(&own.join("added.md"), "more\n");
    skills.assert_grant_route("own");
    std::fs::remove_file(own.join("added.md")).expect("remove the added file");

    std::fs::remove_file(own.join("ref/NOTES.md")).expect("drop a file");
    skills.assert_grant_route("own");
}

#[test]
fn a_skill_that_holds_or_is_a_link_takes_the_grant_route() {
    let skills = Skills::new("wps-link");
    let own = skills.tree.join(SKILL);
    let trunk = skills.main.join(SKILL);
    std::fs::remove_file(own.join("SKILL.md")).expect("remove the file");
    symlink(trunk.join("SKILL.md"), own.join("SKILL.md")).expect("link the file");
    skills.assert_grant_route("own");
    std::fs::remove_dir_all(&own).expect("remove the skill");
    symlink(trunk, &own).expect("link the skill");
    skills.assert_grant_route("own");
}

// Both links stay inside the worktree and resolve to files the trunk has, so only the refusal
// of the link itself stops them.
#[test]
fn a_link_that_stays_in_the_worktree_takes_the_grant_route() {
    let skills = Skills::new("wps-link-inside");
    let own = skills.tree.join(SKILL);
    std::fs::remove_file(own.join("SKILL.md")).expect("remove the file");
    symlink("ref/NOTES.md", own.join("SKILL.md")).expect("link inside the skill");
    skills.assert_grant_route("own");
    std::fs::remove_dir_all(&own).expect("remove the skill");
    symlink("../../docs/copy", &own).expect("link the skill");
    skills.assert_grant_route("own");
}

#[test]
fn a_skill_the_trunk_does_not_have_takes_the_grant_route() {
    let skills = Skills::new("wps-new");
    write(&skills.tree.join(".claude/skills/new/SKILL.md"), "body\n");
    skills.assert_grant_route("new");
    skills.assert_grant_route("absent");
}

#[test]
fn a_plugin_skill_the_launcher_loads_from_the_main_checkout_needs_no_grant() {
    let skills = Skills::new("wps-plugin");
    // The branch's copy never loads, so what it holds changes nothing.
    write(
        &skills.tree.join("plugins/core/skills/shared/SKILL.md"),
        "changed\n",
    );
    skills.assert_allowed("core:shared");
    skills.assert_allowed("review:shared");
    assert_eq!(skills.lead.requests(), 0);

    write(
        &skills.tree.join("plugins/core/skills/branch/SKILL.md"),
        "body\n",
    );
    skills.assert_grant_route("core:branch");
    skills.assert_grant_route("other:shared");
    write(
        &skills.tree.join("review/.claude/skills/shared/SKILL.md"),
        "nested\n",
    );
    skills.assert_grant_route("review:shared");
    skills.assert_allowed("core:shared");
    // A nested skill takes its frontmatter name, and a command its file name.
    for (plugin, file) in [
        ("review", "review/.claude/skills/other/SKILL.md"),
        ("core", "core/.claude/commands/shared.md"),
    ] {
        std::fs::remove_dir_all(skills.tree.join(plugin)).ok();
        write(&skills.tree.join(file), "---\nname: shared\n---\n");
        skills.assert_grant_route(&format!("{plugin}:shared"));
        std::fs::remove_dir_all(skills.tree.join(plugin)).expect("remove the nested skill");
    }
    let manifest = skills.main.join("plugins/core/.claude-plugin/plugin.json");
    std::fs::remove_file(manifest).expect("remove the manifest");
    skills.assert_grant_route("core:shared");
}

#[test]
fn a_skill_name_that_is_a_path_or_directory_scoped_takes_the_grant_route() {
    let skills = Skills::new("wps-name");
    for name in [
        "",
        "../skills/own",
        "own/",
        "./own",
        "apps/web:own",
        "core:",
        "core:../skills/shared",
        "core:core:shared",
    ] {
        skills.assert_grant_route(name);
    }
}

#[test]
fn a_skill_asked_to_run_outside_the_sandbox_takes_the_grant_route() {
    let skills = Skills::new("wps-unsandboxed");
    let verdict = skills.ask(json!({"skill": "own", "dangerouslyDisableSandbox": true}));
    assert!(!verdict.id().is_empty(), "{}", verdict.message);
}
