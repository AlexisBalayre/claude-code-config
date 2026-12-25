# Glossary

The shared vocabulary. Names in code, docs, and conversation should match these exactly.
When a term is fuzzy, sharpen it here first.

| Term | Meaning |
| :--- | :------ |
| **Adopter** | A project that uses this repository's plugins or template files. |
| **Copy** | A repository that took the template files; `template-sync` or `upstream-sync.sh` brings it later changes. |
| **Template release** | A `template-vX.Y.Z` tag of the whole template, with the skeletons in place of this repository's own docs. |
| **Skeleton** | The blank form of a doc a copy fills, kept under `skeleton/`. |
| **Binary pin** | The `claude-hooks` release a plugin or a copy fetches, with the hashes it must have. |
| **Profile** | `.claude/project.env`: a project's commands, paths, trunk and limits. |
| **Trunk** | The branch changes reach only through a PR (`GIT_TRUNK`). |
| **Guard** | A hook that refuses a call, or a check that fails a push. |
| **Lead** | The session that runs workers, relays approvals and holds the tools workers are denied. |
| **Worker** | A sandboxed session on one issue, in its own worktree. |
| **State directory** | `~/.agent-work/<checkout>`: handoffs, grants, launch files and the lead's store, outside the repository. |
| **Handoff** | A session's notes in the state directory, one status line per step. |
| **Grant** | The user's one-time permission for one refused call of a worker. |
| **Draft** | A protected file a worker writes to the state directory for the lead to install. |
| **Lead's store** | A git repository of the lead's own, read instead of one a worker can write. |
| **Verify record** | The green stamp `verify` puts on a committed tree, which `pre-push` asks for. |
| **Gate lock** | The queue that limits how many heavy commands run at once across worktrees. |
| **Round** | One run of the CI review on a PR. |
