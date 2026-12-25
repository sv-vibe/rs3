#!/bin/bash
# Runs a real rs3 server for live_tests.rs. usage: live_server.sh model|serve|pair
# RS3_TEST_BASE: a disposable copy of the seeded data. RS3_TEST_APP: a built rs3 checkout with scripts/bench-host.ts.
# RS3_TEST_PORT and RS3_TEST_MODEL_PORT: free ports. Start "model" once and leave it running.
set -eu
clean=(env -i "HOME=$RS3_TEST_BASE" USER=rs3 "PATH=$PATH" LANG=en_US.UTF-8 TZ=UTC XDG_RUNTIME_DIR=/tmp)
if [ "$1" = model ]; then
  cd "$RS3_TEST_APP"
  exec "${clean[@]}" "BENCH_MODEL_PORT=$RS3_TEST_MODEL_PORT" node scripts/bench-host.ts "$RS3_TEST_BASE" "$RS3_TEST_PORT" model
fi
cd "$RS3_TEST_APP/apps/server"
# The model process wrote the environment the server and its agent need.
mapfile -d '' vars < <(node -e 'for (const [k, v] of Object.entries(JSON.parse(require("fs").readFileSync(process.argv[1])))) process.stdout.write(`${k}=${v}\0`)' "$RS3_TEST_BASE/bench-env.json")
case "$1" in
  serve) exec env -i "${vars[@]}" node dist/bin.mjs serve --base-dir "$RS3_TEST_BASE" --port "$RS3_TEST_PORT" --host 127.0.0.1 ;;
  pair) env -i "${vars[@]}" node dist/bin.mjs pair --label live-test --base-dir "$RS3_TEST_BASE" | grep -oE 'https?://[^ ]+/pair#token=[^ ]+' ;;
esac
