#!/bin/sh
# Compares core/src/settings with the web app's own code. usage: check.sh
set -e
here=$(cd "$(dirname "$0")" && pwd)
cases=$(mktemp)
trap 'rm -f "$cases"' EXIT
node "$here/settings-cases.mjs" "$here/../../../.." "$cases"
RS3_SETTINGS_CASES="$cases" cargo test --manifest-path "$here/../../Cargo.toml" -p rs3-core --offline settings::tests::matches_the_web_app -- --ignored --nocapture
