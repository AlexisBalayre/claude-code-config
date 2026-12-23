//! Which installed plugin folder a launch takes from `claude plugin list --json`.
mod common;

use common::{executable, write, TempDir};
use serde_json::json;

include!("../src/installed_plugins.rs");

const ID: &str = "guards@claude-code-config";

#[test]
fn only_the_named_plugins_enabled_ids_are_read() {
    let settings = r#"{"enabledPlugins": {"guards@a": true, "guards@b": false,
        "guards-extra@a": true, "review@a": true}}"#;
    assert_eq!(enabled(settings, "guards"), ["guards@a"]);
    assert!(enabled("", "guards").is_empty());
}

#[test]
fn the_projects_install_wins_over_the_users_and_no_other_counts() {
    let tmp = TempDir::new("install-path");
    let main = tmp.path().join("main");
    std::fs::create_dir(&main).expect("a main checkout");
    let folder = |name: &str| {
        let folder = tmp.path().join(name);
        write(&folder.join(".claude-plugin/plugin.json"), "{}");
        folder
    };
    let row = |scope: &str, project: Option<&Path>, at: &Path, on: bool| json!({"id": ID, "scope": scope, "enabled": on, "installPath": at, "projectPath": project});
    let (user, project, other) = (folder("user"), folder("project"), folder("other"));
    let elsewhere = row("project", Some(tmp.path()), &other, true);
    let users = row("user", None, &user, true);
    let found = |rows: &[Value]| install_path(rows, &main, ID);

    let here = row("project", Some(&main), &project, true);
    assert_eq!(
        found(&[elsewhere.clone(), users.clone(), here]),
        Some(project.clone())
    );
    assert_eq!(found(&[elsewhere.clone(), users.clone()]), Some(user));
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&main, &link).expect("a link");
    let linked = row("project", Some(&link), &project, true);
    assert_eq!(found(&[linked]), Some(project.clone()));
    assert_eq!(found(&[elsewhere]), None);
    assert_eq!(found(&[row("project", Some(&main), &project, false)]), None);
    assert_eq!(found(&[row("local", None, &project, true)]), None);
    let gone = tmp.path().join("gone");
    assert_eq!(found(&[row("user", None, &gone, true)]), None);
    let review = "review@claude-code-config";
    assert_eq!(install_path(&[users], &main, review), None);
}

#[test]
fn a_list_that_fails_hangs_or_is_no_list_is_an_error() {
    let tmp = TempDir::new("installed");
    let claude = tmp.path().join("claude");
    let list = |script: &str, limit| {
        executable(&claude, &format!("#!/bin/sh\n{script}\n"));
        let claude = claude.to_str().expect("a UTF-8 path");
        installed(claude, tmp.path(), Duration::from_secs(limit))
    };
    let rows = list(r#"echo '[{"id": "a"}]'"#, 20);
    assert_eq!(rows, Ok(vec![json!({"id": "a"})]));
    for (script, limit, why) in [
        ("echo '[]'; exit 3", 20, "exit status: 3"),
        ("echo nothing", 20, "expected"),
        ("exec sleep 30", 1, "no answer in 1s"),
    ] {
        let start = std::time::Instant::now();
        let error = list(script, limit).expect_err(script);
        assert!(error.contains(why), "{error}");
        assert!(start.elapsed() < Duration::from_secs(15), "not killed");
    }
}
