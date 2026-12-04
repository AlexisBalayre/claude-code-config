mod common;
use common::{git, hook, run, write, TempDir};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

/// Render `payload` with an empty HOME-based registry under `home`, escapes removed.
fn lines(home: &TempDir, payload: &Value) -> [String; 3] {
    plain(&raw(home, &payload.to_string()))
}

fn raw(home: &TempDir, input: &str) -> String {
    let out = run(hook("statusline").env("HOME", home.path()), input);
    assert_eq!(out.code, 0, "{}", out.text());
    out.stdout
}

fn plain(rendered: &str) -> [String; 3] {
    let mut text = String::new();
    let mut escape = false;
    for c in rendered.chars() {
        match c {
            '\x1b' => escape = true,
            'm' if escape => escape = false,
            _ if !escape => text.push(c),
            _ => {}
        }
    }
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines.try_into().expect("three lines")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock past 1970")
        .as_secs()
}

fn colored(color: u8, text: &str) -> String {
    format!("\x1b[38;5;{color}m{text}\x1b[0m")
}

fn bar(filled: usize) -> String {
    format!("{}{}", "━".repeat(filled), "─".repeat(28 - filled))
}

// The expected bytes are what the shell status line printed for this payload.
#[test]
fn a_full_payload_renders_the_three_colored_lines() {
    let home = TempDir::new("sl-full");
    write(
        &home.path().join(".claude/sessions/1.json"),
        r#"{"name":"scan-name","sessionId":"sid-1"}"#,
    );
    let payload = json!({
        "workspace": {"current_dir": format!("{}/proj", home.path().display())},
        "model": {"display_name": "Fable"},
        "version": "2.1.0",
        "effort": {"level": "high"},
        "worktree": {"branch": "main"},
        "session_id": "sid-1",
        "context_window": {
            "used_percentage": 62.5,
            "context_window_size": 200000,
            "total_input_tokens": 1234567,
            "total_output_tokens": 890,
        },
        "cost": {"total_cost_usd": 1.005, "total_duration_ms": 1800000},
        "rate_limits": {
            "five_hour": {"used_percentage": 81.9, "resets_at": now() + 11130},
            "seven_day": {"used_percentage": 50, "resets_at": now() + 176430},
        },
    });
    let want = concat!(
        "\x1b[1m\x1b[38;5;75m~/proj\x1b[0m\x1b[38;5;240m · \x1b[0m\x1b[38;5;203m main\x1b[0m",
        "\x1b[38;5;240m · \x1b[0m\x1b[1m\x1b[38;5;215mFable\x1b[0m \x1b[38;5;245mv2.1.0\x1b[0m",
        "\x1b[38;5;240m · \x1b[0m\x1b[38;5;243meff\x1b[0m \x1b[38;5;176mhigh\x1b[0m",
        "\x1b[38;5;240m · \x1b[0m\x1b[38;5;109m@scan-name\x1b[0m\n",
        " \x1b[38;5;243mctx\x1b[0m \x1b[38;5;221m━━━━━━━━━━━━━━━━━\x1b[0m",
        "\x1b[38;5;238m───────────\x1b[0m \x1b[38;5;221m\x1b[1m62%\x1b[0m",
        " \x1b[38;5;243mof 200k\x1b[0m\x1b[38;5;240m · \x1b[0m\x1b[38;5;243m5h\x1b[0m",
        " \x1b[38;5;203m\x1b[1m81%\x1b[0m \x1b[38;5;243m↻3h05m\x1b[0m",
        "\x1b[38;5;240m · \x1b[0m\x1b[38;5;243m7d\x1b[0m \x1b[38;5;221m\x1b[1m50%\x1b[0m",
        " \x1b[38;5;243m↻2d01h\x1b[0m\n",
        " \x1b[38;5;243mtkn\x1b[0m \x1b[1m\x1b[38;5;255m1,235,457\x1b[0m",
        "\x1b[38;5;240m · \x1b[0m\x1b[38;5;117m↓1,234,567\x1b[0m \x1b[38;5;180m↑890\x1b[0m",
        "\x1b[38;5;240m · \x1b[0m\x1b[1m\x1b[38;5;156m$1.00\x1b[0m",
        " \x1b[38;5;249m$2.01/h\x1b[0m\n",
    );
    assert_eq!(raw(&home, &payload.to_string()), want);
}

#[test]
fn an_empty_payload_renders_the_defaults() {
    let home = TempDir::new("sl-empty");
    let [first, second, third] = lines(&home, &json!({}));
    assert_eq!(first, "~ · Claude");
    assert_eq!(second, format!(" ctx {} 0%", bar(0)));
    assert_eq!(third, " tkn 0 · ↓0 ↑0 · $0.00");
}

#[test]
fn an_unreadable_payload_leaves_directory_and_model_blank() {
    let home = TempDir::new("sl-garbage");
    let out = run(
        hook("statusline")
            .env("HOME", home.path())
            .current_dir(home.path()),
        "garbage",
    );
    assert_eq!(out.code, 0, "{}", out.text());
    assert_eq!(plain(&out.stdout)[0], " · ");
}

#[test]
fn the_directory_is_current_dir_before_cwd() {
    let home = TempDir::new("sl-cwd");
    let payload = json!({"workspace": {"current_dir": "/nowhere/a"}, "cwd": "/nowhere/b"});
    assert_eq!(lines(&home, &payload)[0], "/nowhere/a · Claude");
    let payload = json!({"cwd": "/nowhere/b"});
    assert_eq!(lines(&home, &payload)[0], "/nowhere/b · Claude");
}

#[test]
fn the_model_is_its_display_name_before_its_id() {
    let home = TempDir::new("sl-model");
    let payload = json!({"model": {"display_name": "Fable", "id": "claude-x"}});
    assert_eq!(lines(&home, &payload)[0], "~ · Fable");
    let payload = json!({"model": {"display_name": null, "id": "claude-x"}});
    assert_eq!(lines(&home, &payload)[0], "~ · claude-x");
}

#[test]
fn the_version_and_effort_show_when_present() {
    let home = TempDir::new("sl-version");
    let payload = json!({"version": "2.1.0", "effort": {"level": "high"}});
    assert_eq!(lines(&home, &payload)[0], "~ · Claude v2.1.0 · eff high");
    let payload = json!({"version": "", "effort": {"level": ""}});
    assert_eq!(lines(&home, &payload)[0], "~ · Claude");
}

#[test]
fn the_branch_comes_from_the_payload_and_main_is_red() {
    let home = TempDir::new("sl-branch");
    for (branch, color) in [("main", 203), ("feature/x", 183)] {
        let out = raw(&home, &json!({"worktree": {"branch": branch}}).to_string());
        assert!(
            out.contains(&colored(color, &format!(" {branch}"))),
            "{out:?}"
        );
    }
}

#[test]
fn the_branch_falls_back_to_git_in_the_directory() {
    let home = TempDir::new("sl-git");
    let repo = home.path().join("repo");
    std::fs::create_dir(&repo).expect("create the repo directory");
    git(&repo, &["init", "-q", "-b", "topic"]);
    for payload in [
        json!({"cwd": repo}),
        json!({"cwd": repo, "worktree": {"branch": ""}}),
    ] {
        assert_eq!(lines(&home, &payload)[0], "~/repo ·  topic · Claude");
    }
}

#[test]
fn the_session_name_comes_from_the_parent_process_entry_first() {
    let home = TempDir::new("sl-session");
    let config = home.path().join("config");
    write(
        &config.join("sessions/1.json"),
        r#"{"name":"by-id","sessionId":"sid-1"}"#,
    );
    let render = |payload: Value| {
        let out = run(
            hook("statusline")
                .env("HOME", home.path())
                .env("CLAUDE_CONFIG_DIR", &config),
            &payload.to_string(),
        );
        plain(&out.stdout)[0].clone()
    };
    assert_eq!(
        render(json!({"session_id": "sid-1"})),
        "~ · Claude · @by-id"
    );
    assert_eq!(render(json!({"session_id": "other"})), "~ · Claude");
    assert_eq!(render(json!({})), "~ · Claude");
    // The test process is the parent of the binary it spawns.
    write(
        &config.join(format!("sessions/{}.json", std::process::id())),
        r#"{"name":"by-pid"}"#,
    );
    assert_eq!(
        render(json!({"session_id": "sid-1"})),
        "~ · Claude · @by-pid"
    );
}

#[test]
fn the_context_percentage_sets_the_bar_and_its_color() {
    let home = TempDir::new("sl-context");
    for (used, percent, filled, color) in [
        (49.9, 49, 13, 114),
        (50.0, 50, 14, 221),
        (74.9, 74, 20, 221),
        (75.0, 75, 21, 203),
        (130.0, 130, 28, 203),
    ] {
        let payload = json!({"context_window": {"used_percentage": used}});
        let out = raw(&home, &payload.to_string());
        assert_eq!(plain(&out)[1], format!(" ctx {} {percent}%", bar(filled)));
        let want = colored(color, &format!("\x1b[1m{percent}%"));
        assert!(out.contains(&want), "{used}: {out:?}");
    }
}

#[test]
fn a_missing_percentage_is_computed_from_the_current_usage() {
    let home = TempDir::new("sl-computed");
    let payload = json!({"context_window": {
        "context_window_size": 200000,
        "current_usage": {
            "input_tokens": 1000,
            "cache_creation_input_tokens": null,
            "cache_read_input_tokens": 150000,
        },
    }});
    assert_eq!(
        lines(&home, &payload)[1],
        format!(" ctx {} 76% of 200k", bar(21))
    );
}

fn gauge(used: f64, tokens: u64, size: u64) -> String {
    let home = TempDir::new("sl-gauge");
    let payload = json!({"context_window": {
        "used_percentage": used,
        "context_window_size": size,
        "current_usage": {"input_tokens": tokens},
    }});
    lines(&home, &payload)[1].clone()
}

#[test]
fn the_size_is_the_window_the_percentage_is_of() {
    // An auto-compact window of 200k under a 1000k model window.
    let want = format!(" ctx {} 47% of 200k", bar(13));
    assert_eq!(gauge(47.0, 94000, 1_000_000), want);
    // No auto-compact window: the percentage is of the model window.
    assert_eq!(gauge(47.0, 94000, 200_000), want);
    let want = format!(" ctx {} 10% of 1000k", bar(2));
    assert_eq!(gauge(10.0, 100_000, 1_000_000), want);
    // A whole-number percentage that a model window fits keeps that window, not a nearby guess.
    let want = format!(" ctx {} 10% of 1000k", bar(2));
    assert_eq!(gauge(10.0, 95_000, 1_000_000), want);
    // A rounded percentage still derives the window to the nearest 10k.
    assert_eq!(
        gauge(47.0, 93_500, 1_000_000),
        format!(" ctx {} 47% of 200k", bar(13))
    );
    // The derived window never exceeds the model window.
    assert_eq!(
        gauge(47.0, 94_000, 100_000),
        format!(" ctx {} 47% of 100k", bar(13))
    );
    // 5% is not below 5%, so the size prints.
    assert_eq!(
        gauge(5.0, 10_000, 200_000),
        format!(" ctx {} 5% of 200k", bar(1))
    );
    // Below 5% the rounding of the percentage makes the window a guess, so no size prints.
    assert_eq!(gauge(4.0, 8000, 1_000_000), format!(" ctx {} 4%", bar(1)));
}

#[test]
fn the_token_totals_are_grouped_by_thousands() {
    let home = TempDir::new("sl-tokens");
    let payload = json!({"context_window": {
        "total_input_tokens": 100000,
        "total_output_tokens": 1000,
    }});
    assert_eq!(
        lines(&home, &payload)[2],
        " tkn 101,000 · ↓100,000 ↑1,000 · $0.00"
    );
}

#[test]
fn the_burn_rate_needs_a_duration() {
    let home = TempDir::new("sl-cost");
    let payload = json!({"cost": {"total_cost_usd": 3, "total_duration_ms": 7200000}});
    assert!(lines(&home, &payload)[2].ends_with("$3.00 $1.50/h"));
    let payload = json!({"cost": {"total_cost_usd": 3}});
    assert!(lines(&home, &payload)[2].ends_with("$3.00"));
}

#[test]
fn each_rate_limit_shows_its_percentage_color_and_countdown() {
    let home = TempDir::new("sl-limits");
    for (window, label) in [("five_hour", "5h"), ("seven_day", "7d")] {
        for (used, percent, color) in [(49.9, 49, 114), (50.0, 50, 221), (80.0, 80, 203)] {
            let payload = json!({"rate_limits": {window: {"used_percentage": used}}});
            let out = raw(&home, &payload.to_string());
            assert!(plain(&out)[1].ends_with(&format!("% · {label} {percent}%")));
            let want = colored(color, &format!("\x1b[1m{percent}%"));
            assert!(out.contains(&want), "{window} {used}: {out:?}");
        }
        for (ahead, left) in [(2730, " ↻45m"), (3630, " ↻1h00m"), (90030, " ↻1d01h")] {
            let limit = json!({"used_percentage": 1, "resets_at": now() + ahead});
            let payload = json!({"rate_limits": {window: limit}});
            let second = &lines(&home, &payload)[1];
            assert!(second.ends_with(&format!("{label} 1%{left}")), "{second}");
        }
        let limit = json!({"used_percentage": 1, "resets_at": now() - 60});
        let payload = json!({"rate_limits": {window: limit}});
        assert!(lines(&home, &payload)[1].ends_with("1%"));
    }
}
