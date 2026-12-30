#!/usr/bin/env bash

# Downloads neither Zig nor Ghostty: put the pinned Zig on PATH or name it in GHOSTTY_ZIG, and check
# out Ghostty at the pinned revision in GHOSTTY_SOURCE_DIR. Zig itself still fetches the packages
# Ghostty needs, unless they are in its cache (ZIG_GLOBAL_CACHE_DIR).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WEB_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_DIR="$(cd "${WEB_DIR}/../.." && pwd)"
CANONICAL_VENDOR_DIR="${REPO_DIR}/native/libghostty-vt"
VENDOR_DIR="${REPO_DIR}/packages/terminal-ghostty/src/vendor"

GHOSTTY_REVISION="$(tr -d '[:space:]' < "${CANONICAL_VENDOR_DIR}/VERSION")"
GHOSTTY_SOURCE_DIR="${GHOSTTY_SOURCE_DIR:-${HOME}/.cache/rs3/ghostty-${GHOSTTY_REVISION:0:8}}"
GHOSTTY_ZIG_VERSION="${GHOSTTY_ZIG_VERSION:-0.17.0}"
GHOSTTY_ZIG="${GHOSTTY_ZIG:-}"

log() {
  printf '[libghostty-vt-wasm] %s\n' "$*"
}

die() {
  printf '[libghostty-vt-wasm] error: %s\n' "$*" >&2
  exit 1
}

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

ensure_zig() {
  if [[ -n "${GHOSTTY_ZIG}" ]]; then
    [[ -x "${GHOSTTY_ZIG}" ]] || die "GHOSTTY_ZIG is not executable: ${GHOSTTY_ZIG}"
    # The build runs from the Ghostty checkout, so pin a relative path to the invocation directory.
    GHOSTTY_ZIG="$(cd "$(dirname "${GHOSTTY_ZIG}")" && pwd)/$(basename "${GHOSTTY_ZIG}")"
    return
  fi
  if command -v zig >/dev/null 2>&1 && [[ "$(zig version)" == "${GHOSTTY_ZIG_VERSION}" ]]; then
    GHOSTTY_ZIG="$(command -v zig)"
    return
  fi
  die "Zig ${GHOSTTY_ZIG_VERSION} is not on PATH: install it from https://ziglang.org/download/ or set GHOSTTY_ZIG"
}

ensure_ghostty_source() {
  require_cmd git
  local actual_revision
  # Without a repository of its own, Git would answer for one around the folder.
  [[ -e "${GHOSTTY_SOURCE_DIR}/.git" ]] || \
    die "no Ghostty checkout in ${GHOSTTY_SOURCE_DIR}: clone https://github.com/ghostty-org/ghostty there or set GHOSTTY_SOURCE_DIR"
  actual_revision="$(git -C "${GHOSTTY_SOURCE_DIR}" rev-parse HEAD)"
  [[ "${actual_revision}" == "${GHOSTTY_REVISION}" ]] || \
    die "expected Ghostty ${GHOSTTY_REVISION} in ${GHOSTTY_SOURCE_DIR}, found ${actual_revision}"
}

ensure_zig
ensure_ghostty_source

build_root="$(mktemp -d)"
trap 'rm -rf "${build_root}"' EXIT

log "building ${GHOSTTY_REVISION} for wasm32-freestanding"
(
  cd "${GHOSTTY_SOURCE_DIR}"
  # The pinned revision rides along as semver build metadata so the artifact
  # identifies its own provenance through ghostty_build_info(); mobile's
  # VERSION file stays the single source of truth for the pin.
  # The web terminal never calls the snapshot, search, or color C APIs;
  # dropping them keeps the download inside the runtime ABI test budget.
  "${GHOSTTY_ZIG}" build \
    -Demit-lib-vt \
    -Dtarget=wasm32-freestanding \
    -Doptimize=ReleaseSmall \
    -Dstrip=true \
    -Dvt-features=-snapshot,-search,-color \
    -Dlib-version-string="1.0.2+${GHOSTTY_REVISION}" \
    -p "${build_root}"
)

mkdir -p "${VENDOR_DIR}"
cp "${build_root}/bin/ghostty-vt.wasm" "${VENDOR_DIR}/ghostty-vt.wasm"
"${GHOSTTY_ZIG}" build-exe \
  "${SCRIPT_DIR}/ghostty-write-pty.zig" \
  -target wasm32-freestanding \
  -O ReleaseSmall \
  -fno-entry \
  -rdynamic \
  -femit-bin="${VENDOR_DIR}/ghostty-write-pty.wasm"
chmod 0644 "${VENDOR_DIR}/ghostty-write-pty.wasm"
log "wrote ${VENDOR_DIR}/ghostty-vt.wasm"
