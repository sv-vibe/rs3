#!/bin/bash
# Makes the installer for Windows. Run it in the image of ../Dockerfile.
# usage: package.sh <version> <app .exe> <server .zip> <Linux server .tar.gz, for WSL> <output folder>
# RS3_SIGN, if set, is a command that signs the file given to it. It runs for the app, the
# uninstaller and the installer.
set -euo pipefail
version=$1 app=$2 server=$3 wsl=$4 out=$(readlink -f "$5")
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
makensis -V2 -WX "-DVERSION=$version" "-DNUMBERS=${version%%-*}" "-DFILES=$files" "-DSIZE=$(du -sk "$files" | cut -f1)" "-DICONS=$here/../icons" \
  "-DOUT=$out/rs3-native-$version-x64-setup.exe" ${sign[@]+"${sign[@]}"} "$here/installer.nsi"
