# `worker-fence`

Event: `PreToolUse`

Denies a file tool's write anywhere but the worktree `AGENT_WORKTREE` names and `handoffs/` in the state directory `AGENT_WORK` names, judged by the path once every link on the way is resolved, the file itself included; a call inside gets no decision, so the permission rules still apply.
The file tools ignore the sandbox, and the project's bare `Edit` and `Write` allows reach the whole disk, which no deny rule can carve one directory out of.
It also denies a path that starts with `~` or holds a `..` segment, a dangling link, a call with no `file_path` or `notebook_path`, and every call when neither variable names a directory that exists.
First of all it denies a call whose written text (`content`, `new_string`, each `edits[].new_string`, `new_source`) carries a review marker (the word `review-cut` or `review-overrule` followed by a colon, in any letter case, with quotes, backslashes and backslash-newlines dropped as the shell drops them), which only the repository owner's own PR comment may carry; naming the marker without the colon is allowed, and an edit whose old text holds one gets no decision.
A Write of a whole file that already holds a marker is refused, so the lead installs such an edit.
