#!/bin/bash
# Makes the installer for Windows, or a zip to unpack and start. Run it in the image of ../Dockerfile.
# usage: package.sh <version> <app .exe> <server .zip> <Linux server .tar.gz, for WSL and SSH> <output folder> [zip]
# RS3_SIGN, if set, is a command that signs the file given to it. It runs for the app, the
# uninstaller and the installer.
set -euo pipefail
version=$1 app=$2 server=$3 wsl=$4 out=$(readlink -f "$5") kind=${6:-installer}
here=$(dirname "$(readlink -f "$0")")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
files=$work/files
mkdir -p "$files" "$out"

cp "$app" "$files/rs3-native.exe"
cp "$(dirname "$app")/rs3-webhost.exe" "$files/"
cp "$here/../icons/rs3-native.ico" "$files/"
unzip -q "$server" -d "$work"
mv "$work"/rs3-*-win32-x64 "$files/server"
cp "$wsl" "$files/wsl-runtime.tar.gz"
sha256sum "$files/wsl-runtime.tar.gz" | cut -d' ' -f1 > "$files/wsl-runtime.tar.gz.sha256"
sign=()
if [ -n "${RS3_SIGN:-}" ]; then
  $RS3_SIGN "$files/rs3-native.exe"
  $RS3_SIGN "$files/rs3-webhost.exe"
  sign=("-DSIGN=$RS3_SIGN")
fi
if [ "$kind" = zip ]; then
  # One folder, so unpacking it "here" does not scatter files.
  mv "$files" "$work/rs3-native-$version"
  (cd "$work" && zip -q -r -X "$out/rs3-native-$version-windows-x64.zip" "rs3-native-$version")
  exit
fi
# Windows wants four numbers.
numbers=${version%%-*}
[[ $numbers == *.*.*.* ]] || numbers=$numbers.0
makensis -V2 -WX "-DVERSION=$version" "-DNUMBERS=$numbers" "-DFILES=$files" "-DSIZE=$(du -sk "$files" | cut -f1)" "-DICONS=$here/../icons" \
  "-DOUT=$out/rs3-native-$version-x64-setup.exe" ${sign[@]+"${sign[@]}"} "$here/installer.nsi"
