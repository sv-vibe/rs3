#!/bin/sh
# Fails if the compiled shaders here are not those of the GPUI version in Cargo.lock. GPUI's build
# takes any files, and wrong ones only show as misdrawn gradients, underlines and images.
set -eu
here=$(dirname "$(readlink -f "$0")")
source=$(cargo metadata --locked --format-version 1 --manifest-path "$here/../../../Cargo.toml" |
  python3 -c 'import json, os, sys; print(*(os.path.dirname(p["manifest_path"]) for p in json.load(sys.stdin)["packages"] if p["name"] == "gpui_renderer_d3d11"))')/src/shaders.hlsl
if [ "$(sha256sum <"$source" | cut -d' ' -f1)" != "$(cat "$here/shaders.sha256")" ]; then
  echo "GPUI's shaders changed. Copy $source to a Windows machine, run compile.ps1 there, and replace the .cso files and shaders.sha256 here." >&2
  exit 1
fi
