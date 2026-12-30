#!/bin/bash
# Builds the server archives the packages ship. Run it in the image of ./Dockerfile, on a copy of the
# repo with its node_modules, because it writes into that copy.
# usage: build-server.sh <repo copy> <output folder> <version> <linux monitor> <windows monitor> [folder of programs for the Linux server]
set -euo pipefail
product=$1 out=$2 version=$3 linux_monitor=$4 windows_monitor=$5 programs=${6:-}
cd "$product"
export PATH="$product/node_modules/.bin:$PATH" npm_config_store_dir="$out/pnpm-store"
# What `vp run --filter rs3 build` does, without its task runner, which hung on a CI runner with Linux 3.10.
[ -f apps/server/dist/client/index.html ] || {
  (cd apps/web && vp build && node ../../scripts/apply-web-brand-assets.ts)
  (cd apps/server && node scripts/cli.ts build)
}
mkdir -p "$out/monitor-linux" "$out/monitor-win"
cp "$linux_monitor" "$out/monitor-linux/rs3-resource-monitor"
cp "$windows_monitor" "$out/monitor-win/rs3-resource-monitor.exe"
# Each build empties dist-exe first.
(cd apps/server && node scripts/cli.ts build-exe)
node scripts/build-cli-archive.ts --platform linux --arch x64 --version "$version" --output-dir "$out" --resource-monitor-dir "$out/monitor-linux" ${programs:+--programs-dir "$programs"}
(cd apps/server && node scripts/cli.ts build-exe --target win-x64)
node scripts/build-cli-archive.ts --platform win --arch x64 --version "$version" --output-dir "$out" --resource-monitor-dir "$out/monitor-win"
