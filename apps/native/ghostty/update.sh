#!/bin/bash
# Rebuilds lib/ and src/bindings.rs from the revision the product pins. Needs the network, bash,
# git, curl and libclang. Usage: update.sh <repo root> <empty or reused work folder>
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); vendor=$(cd "$1/native/libghostty-vt" && pwd); mkdir -p "$2"; work=$(cd "$2" && pwd)
revision=$(tr -d '[:space:]' < "$vendor/VERSION"); zig_version=0.17.0
zig_sha=1cbe9df9f27e6b78d14ccbca43b6703a404ef79ef1c463de901d7f088d4e2026
export ZIG_GLOBAL_CACHE_DIR=$work/zigcache ZIG_LOCAL_CACHE_DIR=$work/zigcache/local

if [ ! -x "$work/zig/zig" ]; then
  curl -fsSL "https://ziglang.org/download/$zig_version/zig-x86_64-linux-$zig_version.tar.xz" -o "$work/zig.tar.xz"
  echo "$zig_sha  $work/zig.tar.xz" | sha256sum -c -
  mkdir -p "$work/zig"; tar -xJf "$work/zig.tar.xz" --strip-components=1 -C "$work/zig"
fi
[ -d "$work/ghostty/.git" ] || git clone -q --filter=blob:none --no-checkout https://github.com/ghostty-org/ghostty.git "$work/ghostty"
git -C "$work/ghostty" fetch -q --depth=1 origin "$revision"
git -C "$work/ghostty" checkout -q --detach "$revision"
command -v bindgen >/dev/null || { cargo install --locked --version 0.73.2 --root "$work/tools" bindgen-cli; PATH=$work/tools/bin:$PATH; }

# Left out: what this client does not draw or call. Windows uses the GNU ABI because Zig cannot
# cross-compile the C++ parts for MSVC; the result only needs ntdll, kernel32 and the C runtime,
# so it links into an MSVC program.
build() {
  local out=$work/out/$1 try
  for try in 1 2 3; do # Zig 0.17.0 can crash while it downloads packages.
    (cd "$work/ghostty" && "$work/zig/zig" build -Demit-lib-vt -Dtarget="$1" -Doptimize=ReleaseFast -Dstrip=true \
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
