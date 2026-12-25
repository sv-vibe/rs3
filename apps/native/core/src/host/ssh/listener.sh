# A live PID in a stale runtime file might have been recycled. Require its
# process to own the socket before adopting the port.
owns_listener() {
  pid_ours "$1" || return 1
  port_hex="$(printf '%04X' "$2")" || return 1
  sockets="$(awk -v port=":$port_hex" '$4=="0A" && substr($2,length($2)-4)==port {print $10}' /proc/net/tcp /proc/net/tcp6 2>/dev/null || true)"
  [ -n "$sockets" ] || return 1
  for descriptor in /proc/"$1"/fd/*; do
    target="$(readlink "$descriptor" 2>/dev/null || true)"
    case "$target" in
      socket:*) for inode in $sockets; do
        [ "$target" != "socket:[$inode]" ] || return 0
      done ;;
    esac
  done
  return 1
}
