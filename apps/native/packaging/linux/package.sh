#!/bin/bash
# Makes the .deb and the AppImage. Run it in the image of ../Dockerfile.
# usage: package.sh <version> <app executable> <server .tar.gz> <AppImage runtime> <output folder>
# RS3_SIGN, if set, is a command that signs the file given to it.
set -euo pipefail
version=$1 app=$2 server=$3 runtime=$4 out=$5
here=$(dirname "$(readlink -f "$0")")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# runtime-x86_64 of type2-runtime 20251108. It starts every AppImage, so no other one is taken.
echo "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  $runtime" | sha256sum -c - >&2
sign() { if [ -n "${RS3_SIGN:-}" ]; then $RS3_SIGN "$1"; fi; }
mkdir -p "$out"

root=$work/root lib=$work/root/usr/lib/rs3-native
mkdir -p "$lib/server" "$root/usr/bin" "$root/usr/share/applications" "$root/DEBIAN"
install -m 755 "$app" "$lib/rs3-native"
install -m 755 "$(dirname "$app")/rs3-webhost" "$lib/rs3-webhost"
tar -xzf "$server" -C "$lib/server" --strip-components=1 --no-same-owner
ln -s ../lib/rs3-native/rs3-native "$root/usr/bin/rs3-native"
cp "$here/rs3-native.desktop" "$root/usr/share/applications/"
for size in 192 512; do
  install -D -m 644 "$here/../icons/rs3-native-$size.png" "$root/usr/share/icons/hicolor/${size}x$size/apps/rs3-native.png"
done
chmod -R u+w,go-w,a+rX "$root"
# A folder shared with the host can change the modes of new files. Keep TMPDIR inside the container.
for program in rs3-native rs3-webhost server/rs3; do
  [ -x "$lib/$program" ] || { echo "$program is not executable" >&2; exit 1; }
done

cat > "$root/DEBIAN/control" <<END
Package: rs3-native
Version: ${version/-/\~}
Architecture: amd64
Section: devel
Priority: optional
Maintainer: rs3 <rs3@localhost>
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: libc6 (>= 2.35), libstdc++6, libgcc-s1, libfontconfig1, libfreetype6, libx11-6, libx11-xcb1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libvulkan1, libegl1, libgtk-3-0, libwebkit2gtk-4.1-0
Recommends: mesa-vulkan-drivers, openssh-client, xdg-utils, xdg-desktop-portal, desktop-file-utils, git
Description: Native client for OpenCode agents
 Runs agents on this computer with the rs3 server it brings, and follows those
 on other computers over the network or SSH.
END
dpkg-deb --root-owner-group -Zxz -z6 --build "$root" "$out/rs3-native_${version}_amd64.deb"

dir=$work/AppDir
mkdir "$dir"
mv "$root/usr" "$dir/usr"
ln -s usr/bin/rs3-native "$dir/AppRun"
ln -s usr/share/applications/rs3-native.desktop "$dir/rs3-native.desktop"
cp "$here/../icons/rs3-native-512.png" "$dir/rs3-native.png"
ln -s rs3-native.png "$dir/.DirIcon"
mksquashfs "$dir" "$work/image" -root-owned -noappend -comp zstd -Xcompression-level 19 -quiet -no-progress
image=$out/rs3-native-$version-x86_64.AppImage
cat "$runtime" "$work/image" > "$image"
chmod 755 "$image"
sign "$image"
sign "$out/rs3-native_${version}_amd64.deb"
