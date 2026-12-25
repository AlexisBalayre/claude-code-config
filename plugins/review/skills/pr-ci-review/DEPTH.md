# Requested depth and areas

`SKILL.md` §4 opens this file when `Depth:` is not `standard` or `Areas:` is not `gated`. Every § here is `SKILL.md`'s.

- `Areas:` naming areas spawns exactly those, touched or not, and no other; the depth still sets their instances, and §4's rules their models and efforts. A named `simplicity` or `requirements` on an incremental round is the one exception: do not spawn it, and say in `process_issues` (that area as the component) that it runs on a full review only, which `@claude review full <area>` requests. A named `requirements` on a full review that read no ticket (§3), or under `Depth: quick`, is not spawned either: say why in `process_issues` the same way.
- `Depth: quick` spawns `correctness`, plus `security` when its §4 row gates it in and `qa`, briefed on Test adequacy alone, when its §4 row gates it in on a fix (§5), one instance each.
- `Depth: deep` spawns every area its row gates in, gives `correctness` and `security` two instances whatever the size (the cap), and runs `simplicity` on opus.

A quick or area-restricted round is **partial**: CI marks it from the `Depth:` and `Areas:` lines (you report nothing extra), posts its findings but leaves the `claude-review` verdict to a full pass (a head with no status, or one posted for another PR, turns `pending`), and the next preflight never diffs from its record. Review the full change all the same: a partial round narrows who looks, not what they read.
