# core

Everyday skills and review agents of the claude-code-config template.

```bash
claude plugin marketplace add AlexisBalayre/claude-code-config
claude plugin install core@claude-code-config
```

| Component | Use |
| --- | --- |
| `adapt-to-project` | Run by hand right after copying the template into a repository: fills its project profile and docs |
| `pr-description` | Write a PR title and body, then create or update the PR |
| `file-ticket` | File issues: search for duplicates first, then Goal, Why and Done when |
| `resolve-merge-conflicts` | A merge, pull, rebase or cherry-pick that stopped on a conflict |
| `address-review-comments` | Work a PR's open review threads, with you deciding each call |
| `core:convention-checker` | Check files against `docs/conventions/` |
| `core:security-reviewer` | Review a change against your security model |
| `core:migration-reviewer` | Review schema and migration changes |
| `core:architecture-explainer` | Answer why and how questions about the architecture |

Agents are dispatched by their full name, with the `core:` prefix. The skills and agents read the project's own `.claude/project.env` and `docs/`: that is where a project changes what they do. A project skill or agent of the same name sits beside the plugin's, and the bare name picks the project's.

## Updates

A merge that changes this plugin raises its version. Updates are off by default for this marketplace: switch them on under `/plugin`, Marketplaces, or set `"autoUpdate": true` on its `extraKnownMarketplaces` entry. To review changes before they reach you, add the marketplace pinned to a tag or leave updates off.

Auto-update runs in interactive sessions. In CI and other headless `claude -p` runs, update explicitly with `claude plugin update core@claude-code-config`.
