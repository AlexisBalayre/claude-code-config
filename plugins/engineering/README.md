# engineering

How the claude-code-config template changes [Matt Pocock's skills](https://github.com/mattpocock/skills). Install his plugin beside this one: it holds the general engineering skills (`tdd`, `diagnosing-bugs`, `grilling` and the rest), and nothing here copies them.

```bash
claude plugin marketplace add mattpocock/skills#v1.3.2
claude plugin install mattpocock-skills@mattpocock --scope project
claude plugin install engineering@claude-code-config --marketplace AlexisBalayre/claude-code-config --scope project
```

The tag pins his plugin: move it on purpose, after reading what changed.

| Component | Use |
| --- | --- |
| `house-writing-rules` | This template's rules for a skill, an agent, `AGENTS.md` or `CLAUDE.md`, read on top of `mattpocock-skills:writing-for-agents` |

In a repository built from the template, his skills read and write a `GLOSSARY.md` at the root. The vocabulary lives in `docs/glossary.md` and the decisions in `docs/adr/`: say so in `AGENTS.md`, or they start a second glossary.
