#!/usr/bin/env bash
# Regenerates the Rust types from packages/contracts. With --check, changes nothing and fails when
# they are stale.
set -euo pipefail
wire=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$wire/../../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

node "$wire/gen/export.mjs" "$repo/packages/contracts" "$work/schema.json"
node "$wire/gen/generate.mjs" "$work/schema.json" "$work/generated.rs" "$work/roundtrip_methods.rs"

stale=0
for file in generated.rs roundtrip_methods.rs; do
  cmp -s "$work/$file" "$wire/src/$file" && continue
  if [[ "${1:-}" == --check ]]; then
    echo "src/$file is stale; run $wire/gen/update.sh" >&2
    stale=1
  else
    cp "$work/$file" "$wire/src/$file"
    echo "updated src/$file"
  fi
done
exit $stale
