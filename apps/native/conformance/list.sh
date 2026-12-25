#!/bin/bash
# Compares the thread list with the product's TypeScript on generated threads, in time zones whose
# clocks change. usage: list.sh [cases] [seed]
set -eo pipefail
cd "$(dirname "$0")"
product=$(realpath ../../..)
cargo build --release --quiet --bin list
for TZ in Europe/Berlin America/New_York Australia/Lord_Howe; do
  export TZ
  node list.mjs "$product" "${1:-300}" "${2:-1}" | "${CARGO_TARGET_DIR:-target}/release/list"
done
