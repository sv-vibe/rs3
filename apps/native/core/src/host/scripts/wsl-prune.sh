set -eu
runtime_parent='/0000rs3home/wsl-runtime'
current_runtime="$runtime_parent/0000rs3runtimeid"
[ -d "$runtime_parent" ] || exit 0
prune_lock="$runtime_parent/.prune.lock"
exec 8> "$prune_lock"
flock -x 8
[ -d /proc/1 ] || exit 0
runtime_in_use() {
  grep -qF -- "$1/" /proc/[0-9]*/cmdline 2>/dev/null
}
previous_runtime=""
for candidate in "$runtime_parent"/sha256-*; do
  [ -d "$candidate" ] || continue
  [ "$candidate" != "$current_runtime" ] || continue
  [ -f "$candidate/.rs3-wsl-runtime-ready" ] || continue
  if [ -z "$previous_runtime" ] || [ "$candidate" -nt "$previous_runtime" ]; then
    previous_runtime="$candidate"
  fi
done
for candidate in "$runtime_parent"/sha256-*; do
  [ -d "$candidate" ] || continue
  [ "$candidate" != "$current_runtime" ] || continue
  [ "$candidate" != "$previous_runtime" ] || continue
  ! runtime_in_use "$candidate" || continue
  candidate_name=${candidate##*/}
  candidate_lock="$runtime_parent/.${candidate_name}.install.lock"
  exec 9> "$candidate_lock"
  flock -n 9 || continue
  selected_marker="$candidate/.rs3-wsl-runtime-selected"
  if [ -f "$selected_marker" ] && find "$selected_marker" -maxdepth 0 -mmin -5 -print -quit | grep -q .; then
    flock -u 9
    continue
  fi
  rm -rf -- "$candidate"
  flock -u 9
done
for scratch in "$runtime_parent"/.*.tmp.* "$runtime_parent"/.*.stale.*; do
  [ -d "$scratch" ] || continue
  find "$scratch" -maxdepth 0 -mmin +120 -print -quit | grep -q . || continue
  rm -rf -- "$scratch"
done