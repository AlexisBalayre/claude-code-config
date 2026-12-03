# `worker-secrets`

Event: `PreToolUse`, matcher `Bash`

Registered only in the settings `worker-launch` writes for a worker, never in the shared `.claude/settings.json`.

Denies a Bash call that runs a secrets tool: the same check `worker-permission` applies (`op`, `vault`, macOS's `security`, `aws ssm` or `secretsmanager`, `gcloud secrets`, a script named for secrets), in any letter case (macOS's filesystem finds `SECURITY` as `security`) and behind the wrappers it unwraps (`env`, `sudo`, `exec`, `npx`, `bunx`, `pnpm|npm|yarn exec|dlx`).
A call that only names a tool in an argument, a string or a heredoc gets no decision.
Any other tool gets no decision.
A sandboxed call that `autoAllowBashIfSandboxed` runs never reaches `worker-permission`, and the Bash deny rules from the same table match the call's raw text, which misses another letter case and a package runner; this hook sees every Bash call, so it closes both.
It is a text match like the rest: a call the hook cannot split into words (an open quote) gets no decision, and a script file named for secrets or a package script behind an option stays open.
