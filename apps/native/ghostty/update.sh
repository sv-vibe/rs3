#!/bin/bash
# Rebuilds lib/ and src/bindings.rs from the revision the product pins. Usage:
#   GHOSTTY_ZIG=<zig 0.17.0> GHOSTTY_SOURCE_DIR=<checkout of that revision> update.sh <repo root> <empty or reused work folder>
# Needs bash, git, libclang and bindgen-cli 0.73.2, and downloads none of them. Zig itself still
# fetches the packages Ghostty needs, unless they are in its cache (ZIG_GLOBAL_CACHE_DIR).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); vendor=$(cd "$1/native/libghostty-vt" && pwd); mkdir -p "$2"; work=$(cd "$2" && pwd)
revision=$(tr -d '[:space:]' < "$vendor/VERSION")
export ZIG_GLOBAL_CACHE_DIR=${ZIG_GLOBAL_CACHE_DIR:-$work/zigcache} ZIG_LOCAL_CACHE_DIR=$work/zigcache/local

die() { echo "$1" >&2; exit 1; }
zig=$(command -v "${GHOSTTY_ZIG:-zig}") && zig=$(realpath "$zig") && [ "$("$zig" version)" = 0.17.0 ] || die "Set GHOSTTY_ZIG to Zig 0.17.0, from https://ziglang.org/download/."
ghostty=$(cd "${GHOSTTY_SOURCE_DIR:-/nonexistent}" 2>/dev/null && pwd) && [ -e "$ghostty/.git" ] && [ "$(git -C "$ghostty" rev-parse HEAD)" = "$revision" ] ||
  die "Set GHOSTTY_SOURCE_DIR to a checkout of https://github.com/ghostty-org/ghostty at $revision."
[ "$(bindgen --version 2>/dev/null)" = "bindgen 0.73.2" ] || die "Put bindgen on PATH: cargo install --locked --version 0.73.2 bindgen-cli"

# Left out: what this client does not draw or call. Windows uses the GNU ABI because Zig cannot
# cross-compile the C++ parts for MSVC; the result only needs ntdll, kernel32 and the C runtime,
# so it links into an MSVC program.
build() {
  local out=$work/out/$1 try
  for try in 1 2 3; do # Zig 0.17.0 can crash while it downloads packages.
    (cd "$ghostty" && "$zig" build -Demit-lib-vt -Dtarget="$1" -Doptimize=ReleaseFast -Dstrip=true \
      -Dvt-features=-snapshot,-color,-kitty-graphics,-glyph-protocol -Dlib-version-string="1.0.2+$revision" -p "$out") && break
    [ "$try" -lt 3 ]
  done
  mkdir -p "$here/lib/$2"; cp "$out/lib/$3" "$here/lib/$2/$4"
}
build x86_64-linux-gnu.2.28 x86_64-linux libghostty-vt.a libghostty-vt.a
build aarch64-linux-gnu.2.28 aarch64-linux libghostty-vt.a libghostty-vt.a
build x86_64-windows-gnu x86_64-windows ghostty-vt-static.lib ghostty-vt.lib

cp "$vendor/VERSION" "$vendor/LICENSE" "$here/"
bindgen "$vendor/include/ghostty/vt.h" --allowlist-file '.*ghostty.*' --default-enum-style consts --no-prepend-enum-name \
  --no-doc-comments --no-layout-tests --use-core --merge-extern-blocks --formatter prettyplease --rust-target 1.88 --rust-edition 2024 -o "$here/src/bindings.rs" -- "-I$vendor/include" -std=c23
