#!/bin/bash
# Compares the Rust state with the product's TypeScript on every recording, or on the ones named.
# usage: check.sh [recording.jsonl...]
set -eo pipefail
cd "$(dirname "$0")"
product=$(realpath ../../..)
[ $# -gt 0 ] || set -- ../fixtures/session.jsonl recordings/*.jsonl
cargo build --release --quiet --bin rs3-conformance --bin worklog
bin=${CARGO_TARGET_DIR:-target}/release/rs3-conformance
# All at once: the original waits longer after every repeated mismatch, so most of the time is idle.
mkdir -p out
jobs=()
for recording; do
  name=$(basename "$recording" .jsonl)
  (node oracle.mjs "$product" "$recording" | "$bin" > "out/$name.txt") & jobs+=("$name:$!")
done
status=0
for job in "${jobs[@]}"; do
  wait "${job#*:}" || status=1
  echo "== ${job%%:*}"
  cut -c1-400 "out/${job%%:*}.txt"
done
# The lines of the timeline, from the same recordings.
for recording; do
  [[ $recording == */session.jsonl ]] && continue
  echo "== timeline of $(basename "$recording" .jsonl)"
  "${bin%/*}/worklog" "$recording" | node worklog.mjs "$product" 2>/dev/null | cut -c1-400 || status=1
done
exit $status
