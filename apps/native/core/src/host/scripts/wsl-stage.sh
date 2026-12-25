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
archive_stage=$(mktemp -d "$runtime_parent/.0000rs3runtimeid.tmp.XXXXXX")
printf 'archiveStage:%s\n' "$archive_stage"