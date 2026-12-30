#![deny(unsafe_code)]
mod added_lines;
mod app_token;
mod audit;
mod audit_round;
mod board;
mod check_agent_config;
mod check_dashes;
mod check_plugins;
mod comment_leak;
mod comment_pruner;
mod common;
mod convention_spot_check;
mod cost_retro;
mod ensure_deps;
mod frozen_paths;
mod gate_lock;
mod git_safety;
mod grant;
mod init;
mod install_drafts;
mod install_left;
mod installed_plugins;
mod lead;
mod lead_store;
mod memory_lint;
mod merge_poll;
mod message_form;
mod next_version;
mod nofollow;
mod pin_check;
mod pinned;
mod plugin_dirs;
mod plugin_export;
mod post;
mod post_compact_state;
mod pre_commit;
mod pre_push;
mod protect_generated;
mod push_check;
mod push_gate;
mod quality_checks;
mod ready_check;
mod remove_path;
mod rule_audit;
mod sandbox;
mod scheduled_run;
mod session;
mod size_limits;
mod source_check;
mod stamp;
mod statusline;
mod template_sync;
mod thread;
mod tool_result_size;
mod transcripts;
mod unreviewed_script;
mod validate_file_naming;
mod verify;
mod verify_queue;
mod watch;
mod worker_expand;
mod worker_fence;
mod worker_launch;
mod worker_merge;
mod worker_permission;
mod worker_reads;
mod worker_sign;
mod worker_tmux;
mod worker_tree;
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
    const PINNED: [&str; 5] = [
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
        for (key, value) in common::neutral_config() {
            std::env::set_var(key, value);
        }
    }
    match name {
        "added-lines" => added_lines::run(rest),
        "audit" => lead_store::audit(rest),
        "audit-round" => audit_round::run(rest),
        "rule-audit" => rule_audit::run(rest),
        "cost-retro" => cost_retro::run(rest),
        "scheduled-run" => scheduled_run::run(rest),
        "check-agent-config" => check_agent_config::run(rest),
        "check-dashes" => check_dashes::run(rest),
        "check-plugins" => check_plugins::run(rest),
        "ensure-deps" => ensure_deps::run(rest),
        "gate-lock" => gate_lock::run(rest),
        "verify" => verify::run(rest),
        "sandbox-run" => sandbox::run(rest),
        "verify-queue" => verify_queue::run(rest),
        "watch" => watch::run(rest),
        "app-token" => app_token::run(rest),
        "post" => post::run(rest),
        "thread" => thread::run(rest),
        "store" => lead_store::store(rest),
        "trunk-update" => lead_store::trunk_update(rest),
        "pre-commit" => pre_commit::run(rest),
        "pre-push" => pre_push::run(rest),
        "ready-check" => ready_check::run(rest),
        "board" => board::run(rest),
        "merge-poll" => merge_poll::run(rest),
        "worktree-create" => worktree_create::run(rest),
        "worktree-remove" => worktree_remove::run(rest),
        "grant" => grant::run(rest),
        "init" => init::run(rest),
        "lead" => lead::lead(rest),
        "workers" => lead::workers(rest),
        "memory-lint" => memory_lint::run(rest),
        "next-version" => next_version::run(),
        "plugin-export" => plugin_export::run(rest),
        "statusline" => statusline::run(),
        "template-sync" => template_sync::run(rest),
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
        "message-form" => message_form::run(),
        "worker-fence" => worker_fence::run(),
        "worker-secrets" => worker_permission::run_secrets(),
        "worker-permission" => worker_permission::run(),
        "worker-launch" => worker_launch::run(rest),
        "launch-tick" => worker_launch::tick(rest),
        "worker-merge" => worker_merge::run(rest),
        "install-drafts" => install_drafts::run(rest),
        "remove-path" => remove_path::run(rest),
        "worker-tmux" => worker_tmux::run(rest),
        "source-check" => source_check::run(),
        "pin-check" => pin_check::run(rest),
        // Exit 2 so a typo in the hook wiring blocks instead of failing open.
        _ => {
            eprintln!(
                "claude-hooks: unknown command '{name}': this binary may be older than the checkout, so run `bash setup.sh`, or the guards plugin's `claude-hooks-setup`"
            );
            std::process::exit(2)
        }
    }
}
