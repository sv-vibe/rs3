set -eu
runtime_parent='/0000rs3home/wsl-runtime'
runtime_root="$runtime_parent/0000rs3runtimeid"
ready_marker="$runtime_root/.rs3-wsl-runtime-ready"
runtime_entry_runs() {
  [ -x "$1/rs3" ] && "$1/rs3" --version >/dev/null
}
runtime_server_entry_digest() {
  sha256sum "$1/rs3" 2>/dev/null | cut -d ' ' -f 1
}
runtime_is_ready() {
  [ -f "$ready_marker" ] &&
    runtime_entry_runs "$runtime_root" 2>/dev/null &&
    recorded_entry_digest=$(tr -d '[:space:]' < "$ready_marker" 2>/dev/null) &&
    [ -n "$recorded_entry_digest" ] &&
    [ "$recorded_entry_digest" = "$(runtime_server_entry_digest "$runtime_root")" ]
}
select_runtime() {
  touch "$runtime_root/.rs3-wsl-runtime-selected"
  ln -sfn '0000rs3runtimeid' "$runtime_parent/.current.tmp.$$" &&
    mv -Tf "$runtime_parent/.current.tmp.$$" "$runtime_parent/current" || true
}
mkdir -p "$runtime_parent"
runtime_lock="$runtime_parent/.0000rs3runtimeid.install.lock"
trap 'exit 1' HUP INT TERM
exec 9> "$runtime_lock"
flock -x 9
if runtime_is_ready; then
  select_runtime
  printf 'runtimeRoot:%s\n' "$runtime_root"
  exit 0
fi
archive_sha=$(sha256sum '/0000rs3archive' | cut -d ' ' -f 1)
if [ "$archive_sha" != '0000rs3sha256' ]; then
  printf 'WSL runtime archive does not match its recorded SHA-256 (expected %s, got %s)\n' '0000rs3sha256' "$archive_sha" >&2
  exit 1
fi
runtime_in_use() {
  [ -d /proc/1 ] || return 0
  grep -qF -- "$1/" /proc/[0-9]*/cmdline 2>/dev/null
}
if [ -e "$runtime_root" ]; then
  if runtime_in_use "$runtime_root"; then
    runtime_root_in_use=1
  else
    runtime_root_in_use=0
  fi
  runtime_stale=$(mktemp -d "$runtime_parent/.0000rs3runtimeid.stale.XXXXXX")
  rmdir "$runtime_stale"
  if mv -T "$runtime_root" "$runtime_stale" 2>/dev/null; then
    if [ "$runtime_root_in_use" = 1 ]; then
      touch "$runtime_stale"
    else
      rm -rf "$runtime_stale"
    fi
  fi
fi
runtime_tmp=$(mktemp -d "$runtime_parent/.0000rs3runtimeid.tmp.XXXXXX")
cleanup_runtime_install() { rm -rf "$runtime_tmp"; }
trap cleanup_runtime_install EXIT
tar -xzf '/0000rs3archive' -C "$runtime_tmp" --strip-components=1
if ! runtime_entry_runs "$runtime_tmp"; then
  printf 'WSL runtime archive does not contain a working rs3 executable\n' >&2
  exit 1
fi
installed_entry_digest=$(runtime_server_entry_digest "$runtime_tmp")
if [ -z "$installed_entry_digest" ]; then
  printf 'Could not hash the WSL runtime server entry\n' >&2
  exit 1
fi
printf '%s\n' "$installed_entry_digest" > "$runtime_tmp/.rs3-wsl-runtime-ready"
if mv -T "$runtime_tmp" "$runtime_root" 2>/dev/null; then
  :
elif runtime_is_ready; then
  rm -rf "$runtime_tmp"
else
  printf 'Could not promote WSL runtime cache at %s\n' "$runtime_root" >&2
  exit 1
fi
select_runtime
printf 'runtimeRoot:%s\n' "$runtime_root"