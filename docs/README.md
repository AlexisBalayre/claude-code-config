# Docs

Documentation for this project, organised with [Diátaxis](https://diataxis.fr/):

| Folder              | Answers                | Read when…                                  |
| :------------------ | :--------------------- | :------------------------------------------ |
| `conventions/`      | *How must I code this?* | You're editing files in an area (auto-loaded by `.claude/rules/`). |
| `how-to/`           | *How do I do X?*        | You need the steps for a task.              |
| `reference/`        | *What is the shape?*    | You need the structure of a component or data flow. |
| `explanation/`      | *Why is it like this?*  | You're questioning a design decision.       |
| `adr/`              | *What did we decide?*   | You need the record of a past decision.     |
| `research/`         | *What do the sources say?* | You need findings a research pass captured (created on first use). |

`conventions/` is the **single source of truth** for code style; conventions files contain
obligations only, while system description lives in `reference/`. Unfamiliar term? See the
[Glossary](glossary.md).

A template release ships the files under `skeleton/` in place of this repository's own docs. In a
copy, a page still carrying `TODO(adapt)` markers is a skeleton; `/guards:setup-project` fills it from
the codebase.

## Conventions index

Per-area rules. Read the one for the area you are changing.

- [core](conventions/core.md) — language-agnostic obligations: altitude/YAGNI, comments, errors, logging, naming and structure
- [testing](conventions/testing.md) — testing obligations
- Area docs (`conventions/<area>.md`, each with a `.claude/rules/<area>-conventions.md` symlink to it) are added per project by `/guards:setup-project`

## Reference and explanation

- [explanation/claude-directory.md](explanation/claude-directory.md): what loads when, what `.claude/` holds and what the plugins carry, and how to extend each layer
- [how-to/adopt-the-plugins.md](how-to/adopt-the-plugins.md): set your repository up from the installed plugins, and pin a release
- [how-to/move-to-the-plugins.md](how-to/move-to-the-plugins.md): move a project that copied the template's skills, agents and hooks to the plugins
- [how-to/run-a-lead-and-workers.md](how-to/run-a-lead-and-workers.md): run several issues at once with a lead and worker sessions, from your side: who decides what, the day, one issue from filing to merge
- [how-to/post-as-a-github-app.md](how-to/post-as-a-github-app.md): have workers and the lead post on GitHub as a GitHub App's bot: the permissions and setup
- [how-to/sync-template-releases.md](how-to/sync-template-releases.md): bring a copy of the template's workflows, tools and setup files to a `template-vX.Y.Z` release with `claude-hooks template-sync`
- [how-to/upstream-sync.md](how-to/upstream-sync.md): merge the template's `main` into a private fork or mirror, as a PR, with `scripts/upstream-sync.sh`
- [how-to/test-the-hooks-crate.md](how-to/test-the-hooks-crate.md): run the crate's tests (nextest or cargo test) and mutation-test a file
- [how-to/use-the-ci-review.md](how-to/use-the-ci-review.md): run this template's CI review from another repository without copying the workflow
- [reference/architecture.md](reference/architecture.md) — components, layout, request/data flow, external dependencies, deployment
- [explanation/security-model.md](explanation/security-model.md): trust boundaries, authn/authz, secrets, input validation (the `core:security-reviewer` spec)
- [explanation/claude-code-practices.md](explanation/claude-code-practices.md): the Claude Code practices this setup is built on, each with its why and where it is applied
- [adr/](adr/README.md) — how to record a decision, plus the template
- [agents/](agents/issue-tracker.md): the issue tracker, triage labels and domain docs, as the engineering skills read them
- [glossary.md](glossary.md) — shared vocabulary
