set -eu
STATE_DIR="$HOME/.rs3/ssh-launch/0000rs3statekey0"
PID_FILE="$STATE_DIR/pid"
PORT_FILE="$STATE_DIR/port"
MANAGED_FILE="$STATE_DIR/managed"
LAUNCHER_ID="0000rs3launcherid"
RECORDED_LAUNCHER="$(cat "$STATE_DIR/launcher" 2>/dev/null || true)"
# Another desktop with the same connection details launched this server.
if [ -n "$LAUNCHER_ID" ] && [ -n "$RECORDED_LAUNCHER" ] && [ "$RECORDED_LAUNCHER" != "$LAUNCHER_ID" ]; then
  printf '{"stopped":false}\n'
  exit 0
fi
REMOTE_MANAGED="$(cat "$MANAGED_FILE" 2>/dev/null || true)"
REMOTE_PID="$(cat "$PID_FILE" 2>/dev/null || true)"
pid_ours() {
  [ -n "$1" ] && kill -0 "$1" 2>/dev/null || return 1
  OWN_UID="$(id -u 2>/dev/null || true)"
  [ -n "$OWN_UID" ] || return 1
  if OWNER_STAT="$(ps -o stat= -p "$1" 2>/dev/null)" &&
    OWNER_UID="$(ps -o ruid= -o uid= -p "$1" 2>/dev/null)"; then
    case "$OWNER_STAT" in
      "" | *Z*) return 1 ;;
    esac
  elif [ -r "/proc/$1/status" ]; then
    OWNER_STAT="$(sed -n 's/^State:[[:space:]]*\([A-Za-z]\).*/\1/p' "/proc/$1/status" 2>/dev/null || true)"
    OWNER_UID="$(sed -n 's/^Uid:[[:space:]]*\([0-9]*\)[[:space:]]*\([0-9]*\).*/\1 \2/p' "/proc/$1/status" 2>/dev/null || true)"
    # A thread has a status file too, under its process's Tgid.
    [ "$(sed -n 's/^Tgid:[[:space:]]*//p' "/proc/$1/status" 2>/dev/null || true)" = "$1" ] || return 1
    case "$OWNER_STAT" in
      "" | Z | X) return 1 ;;
    esac
  else
    return 1
  fi
  [ "$(printf '%s' "$OWNER_UID" | tr -s '[:space:]' ' ' | sed 's/^ //; s/ $//')" = "$OWN_UID $OWN_UID" ]
}
managed_server_running() {
  pid_ours "$1" || return 1
  if MANAGED_ARGS="$(ps -ww -o args= -p "$1" 2>/dev/null)"; then
    case "$MANAGED_ARGS" in
      *" serve --host 127.0.0.1 --port "[0-9]*) return 0 ;;
    esac
    return 1
  fi
  ! ps -ww -o args= -p "$$" >/dev/null 2>&1
}
if [ "$REMOTE_MANAGED" != "external" ] && managed_server_running "$REMOTE_PID"; then
  kill "$REMOTE_PID" 2>/dev/null || true
  WAIT_COUNT=0
  # An exited server that nobody reaps still passes kill -0.
  while managed_server_running "$REMOTE_PID" && [ "$WAIT_COUNT" -lt 20 ]; do
    WAIT_COUNT=$((WAIT_COUNT + 1))
    sleep 0.1
  done
  if managed_server_running "$REMOTE_PID"; then
    printf 'Remote rs3 server with PID %s did not stop within 2 seconds. Its ownership files were kept.\n' "$REMOTE_PID" >&2
    exit 1
  fi
fi
rm -f "$PID_FILE" "$PORT_FILE" "$MANAGED_FILE"
printf '{"stopped":true}\n'
