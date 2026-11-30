#![deny(unsafe_code)]
mod added_lines;
mod board;
mod check_agent_config;
mod check_dashes;
mod comment_pruner;
mod common;
mod convention_spot_check;
mod frozen_paths;
mod gate_lock;
mod git_safety;
mod grant;
mod next_version;
mod pinned;
mod post_compact_state;
mod pre_commit;
mod pre_push;
mod protect_generated;
mod push_check;
mod push_gate;
mod quality_checks;
mod ready_check;
mod session;
mod source_check;
mod stamp;
mod statusline;
mod tool_result_size;
mod validate_file_naming;
mod verify;
mod worker_fence;
mod worker_launch;
mod worker_permission;
mod worker_tmux;
mod worktree_create;
mod worktree_remove;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = args.first().map(String::as_str).unwrap_or("");
    let rest = args.get(1..).unwrap_or(&[]);
    // These hooks run outside a worker's sandbox, while the worker can rewrite its worktree's
    // `.git` file and its admin dir's `commondir`: a repository found through them could hold a
    // core.fsmonitor, hook or diff driver that git would run here. push-gate keeps the worker's
    // view, since it checks the config the worker's own push will use and runs nothing from it.
    const PINNED: [&str; 7] = [
        "comment-pruner",
        "convention-spot-check",
        "frozen-paths",
        "git-safety",
        "post-compact-state",
        "quality-checks",
        "statusline",
    ];
    if let Some(common) = std::env::var("AGENT_GIT_COMMON_DIR")
        .ok()
        .filter(|dir| !dir.is_empty() && PINNED.contains(&name))
    {
        std::env::set_var("GIT_COMMON_DIR", &common);
        // A relative path in the pinned config resolves inside the worker's tree, where the
        // worker can put a script there. Command-line config outranks every file, and the pin
        // goes after the entries the user's shell exports, since later ones win. Before git
        // 2.36 a core.fsmonitor of "false" names a hook command; an empty one is off on all.
        let inherited: usize = std::env::var("GIT_CONFIG_COUNT")
            .ok()
            .and_then(|count| count.parse().ok())
            .unwrap_or(0);
        for (i, (key, value)) in [("core.hooksPath", "/dev/null"), ("core.fsmonitor", "")]
            .into_iter()
            .enumerate()
        {
            std::env::set_var(format!("GIT_CONFIG_KEY_{}", inherited + i), key);
            std::env::set_var(format!("GIT_CONFIG_VALUE_{}", inherited + i), value);
        }
        std::env::set_var("GIT_CONFIG_COUNT", (inherited + 2).to_string());
        // With this extension on, git also reads the worktree's own config.worktree, which the
        // worker can write and the pin cannot turn off. Only these two run git that refreshes the
        // index, and as Stop hooks they skip rather than exit 2, which would loop the worker.
        // The file is read by path because config.worktree could say "false". The hook runs only
        // on a clean "false" or an unset key (exit 1): any other result, such as a repository
        // setup the worker broke, skips.
        if ["comment-pruner", "convention-spot-check"].contains(&name) {
            let off = std::process::Command::new("git")
                .env("GIT_DIR", &common)
                .args(["config", "--file", &format!("{common}/config")])
                .args(["--bool", "extensions.worktreeConfig"])
                .stderr(std::process::Stdio::null())
                .output()
                .is_ok_and(|out| {
                    out.status.code() == Some(1)
                        || (out.status.success() && out.stdout == b"false\n")
                });
            if !off {
                eprintln!("claude-hooks {name}: skipped, since extensions.worktreeConfig is on or unreadable in {common} and worker config could run here");
                std::process::exit(0)
            }
        }
    }
    match name {
        "added-lines" => added_lines::run(rest),
        "check-agent-config" => check_agent_config::run(rest),
        "check-dashes" => check_dashes::run(rest),
        "gate-lock" => gate_lock::run(rest),
        "verify" => verify::run(rest),
        "pre-commit" => pre_commit::run(rest),
        "pre-push" => pre_push::run(rest),
        "ready-check" => ready_check::run(rest),
        "board" => board::run(rest),
        "worktree-create" => worktree_create::run(rest),
        "worktree-remove" => worktree_remove::run(rest),
        "grant" => grant::run(rest),
        "next-version" => next_version::run(),
        "statusline" => statusline::run(),
        "comment-pruner" => comment_pruner::run(rest),
        "convention-spot-check" => convention_spot_check::run(),
        "post-compact-state" => post_compact_state::run(),
        "quality-checks" => quality_checks::run(),
        "frozen-paths" => frozen_paths::run(),
        "git-safety" => git_safety::run(),
        "protect-generated" => protect_generated::run(),
        "push-gate" => push_gate::run(),
        "tool-result-size" => tool_result_size::run(),
        "validate-file-naming" => validate_file_naming::run(),
        "worker-fence" => worker_fence::run(),
        "worker-permission" => worker_permission::run(),
        "worker-launch" => worker_launch::run(rest),
        "worker-tmux" => worker_tmux::run(rest),
        "source-check" => source_check::run(),
        // Exit 2 so a typo in the hook wiring blocks instead of failing open.
        _ => {
            eprintln!(
                "claude-hooks: unknown command '{name}': this binary may be older than the checkout, so run `bash scripts/setup.sh`"
            );
            std::process::exit(2)
        }
    }
}
