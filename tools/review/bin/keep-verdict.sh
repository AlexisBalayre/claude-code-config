#!/usr/bin/env bash
# Writes the model's verdict, from VERDICT, to the file named by the argument,
# for the poster to read. A job output that held a masked value was dropped; an
# artifact is masked nowhere and the poster publishes what it reads, so the
# job's tokens, JOB_TOKEN and OAUTH_TOKEN, are replaced first. Only those
# literal values: an encoded copy of one passes.
set -euo pipefail

verdict=$VERDICT
for token in "$JOB_TOKEN" "$OAUTH_TOKEN"; do
  [ -z "$token" ] || verdict=${verdict//"$token"/[redacted]}
done
printf '%s' "$verdict" >"$1"
