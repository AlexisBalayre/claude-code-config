# engineering

How the claude-code-config template changes [Matt Pocock's skills](https://github.com/mattpocock/skills), plus a skill for Obsidian notes. Install his plugin beside this one: it holds the general engineering skills (`tdd`, `diagnosing-bugs`, `grilling` and the rest), and nothing here copies them.

```bash
claude plugin marketplace add mattpocock/skills#v1.3.2
claude plugin install mattpocock-skills@mattpocock --scope project
claude plugin install engineering --marketplace AlexisBalayre/claude-code-config --scope project
```

The tag pins his plugin: move it on purpose, after reading what changed. A `mattpocock` marketplace you already have keeps its own ref: after the add, `claude plugin marketplace list --json` must show it at `v1.3.2`. If it does not, run `claude plugin marketplace remove mattpocock`, undo what that changed in `.claude/settings.json`, and add it again.

| Component | Use |
| --- | --- |
| `house-writing-rules` | This template's rules for a skill, an agent, `AGENTS.md` or `CLAUDE.md`, read on top of `mattpocock-skills:writing-for-agents` |
| `obsidian-vault` | Search, create and organize notes in the Obsidian vault that `OBSIDIAN_VAULT` names |

In a repository built from the template, his skills read and write a `GLOSSARY.md` at the root. The vocabulary lives in `docs/glossary.md` and the decisions in `docs/adr/`: say so in `AGENTS.md`, or they start a second glossary.
