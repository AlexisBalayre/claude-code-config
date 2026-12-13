import { replayCommit } from "./rebase-only.utils";

/**
 * Builds the preflight's replay commit in the model job's checkout, and fails
 * unless it gets the SHA the gate named in the Mode line.
 */
const { GITHUB_WORKSPACE, REPLAY_PRIOR = "", REPLAY_SHA = "", MERGE_BASE = "" } = process.env;
const sha = replayCommit({ cwd: GITHUB_WORKSPACE, prior: REPLAY_PRIOR, mergeBase: MERGE_BASE });
if (sha !== REPLAY_SHA) {
  process.stdout.write(`::error::the rebuilt trunk replay is ${sha}, not the preflight's ${REPLAY_SHA}\n`);
  process.exit(1);
}
