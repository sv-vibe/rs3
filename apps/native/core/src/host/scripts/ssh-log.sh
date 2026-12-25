set -eu
STATE_DIR="$HOME/.rs3/ssh-launch/0000rs3statekey0"
LOG_FILE="$STATE_DIR/server.log"
if [ -f "$LOG_FILE" ]; then
  tail -n 80 "$LOG_FILE" 2>/dev/null || true
fi
