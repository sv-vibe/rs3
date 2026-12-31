set -eu
# sh -s executes complete commands as they arrive. Parse the entire launch before
# taking the lock, then exit without waiting for SSH to deliver EOF.
{
prepend_path_if_dir() {
  if [ -d "$1" ]; then
    case ":$PATH:" in
      *":$1:"*) ;;
      *) PATH="$1:$PATH" ;;
    esac
  fi
}

remote_node_satisfies_engine() {
  RS3_NODE_ENGINE_RANGE=''
  if [ -z "$RS3_NODE_ENGINE_RANGE" ]; then
    return 0
  fi
  node - "$RS3_NODE_ENGINE_RANGE" <<'NODE'
function satisfiesSemverRange(rawVersion, range) {
    const normalizedVersion = String(rawVersion).trim().replace(/^v/, "");
    const versionMatch = normalizedVersion.match(
      /^(\d+)(?:\.(\d+))?(?:\.(\d+)(?:\.\d+)?)?(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/,
    );
    if (!versionMatch) {
      return false;
    }

    const version = {
      major: Number(versionMatch[1]),
      minor: Number(versionMatch[2] || 0),
      patch: Number(versionMatch[3] || 0),
    };

    return range.split("||").some((group) => {
      const comparators = group
        .trim()
        .replace(/(\^|>=|>|<=|<|=)\s+(?=v?\d)/g, "$1")
        .split(/\s+/)
        .filter(Boolean);
      if (comparators.length === 0) {
        return false;
      }
      return comparators.every((comparator) => {
        const match = comparator.trim().match(/^(\^|>=|>|<=|<|=)?\s*v?(\d+(?:\.\d+){0,2})$/);
        if (!match) {
          return false;
        }
        const targetVersion = match[2];
        if (targetVersion === undefined) {
          return false;
        }
        const targetMatch = targetVersion.match(/^(\d+)(?:\.(\d+))?(?:\.(\d+))?$/);
        if (!targetMatch) {
          return false;
        }
        const target = {
          major: Number(targetMatch[1]),
          minor: Number(targetMatch[2] || 0),
          patch: Number(targetMatch[3] || 0),
        };
        const compared =
          version.major !== target.major
            ? version.major > target.major
              ? 1
              : -1
            : version.minor !== target.minor
              ? version.minor > target.minor
                ? 1
                : -1
              : version.patch !== target.patch
                ? version.patch > target.patch
                  ? 1
                  : -1
                : 0;
        const operator = match[1] || "=";
        switch (operator) {
          case "^":
            if (compared < 0) {
              return false;
            }
            if (target.major > 0 || targetMatch[2] === undefined) {
              return version.major === target.major;
            }
            if (target.minor > 0 || targetMatch[3] === undefined) {
              return version.major === 0 && version.minor === target.minor;
            }
            return version.major === 0 && version.minor === 0 && version.patch === target.patch;
          case ">=":
            return compared >= 0;
          case ">":
            return compared > 0;
          case "<=":
            return compared <= 0;
          case "<":
            return compared < 0;
          case "=":
            return compared === 0;
          default:
            return false;
        }
      });
    });
  }
(function remoteNodeEngineCheckMain() {
  const range = process.argv[2] || "";
  const rawVersion =
    process.versions && process.versions.node ? process.versions.node : process.version;

  if (!satisfiesSemverRange(rawVersion, range)) {
    process.stderr.write(
      "Remote node " + rawVersion + " does not satisfy required range " + range + ".\n",
    );
    process.exit(1);
  }
})();
NODE
}

ensure_remote_node_path() {
  if command -v node >/dev/null 2>&1 && remote_node_satisfies_engine >/dev/null 2>&1; then
    return 0
  fi

  prepend_path_if_dir "$HOME/.local/bin"
  prepend_path_if_dir "$HOME/bin"
  prepend_path_if_dir "/opt/homebrew/bin"
  prepend_path_if_dir "/home/linuxbrew/.linuxbrew/bin"
  prepend_path_if_dir "/usr/local/bin"
  prepend_path_if_dir "/usr/bin"
  prepend_path_if_dir "/bin"

  if [ -z "${VOLTA_HOME:-}" ]; then
    VOLTA_HOME="$HOME/.volta"
  fi
  export VOLTA_HOME
  prepend_path_if_dir "$VOLTA_HOME/bin"

  prepend_path_if_dir "$HOME/.asdf/shims"
  prepend_path_if_dir "$HOME/.asdf/bin"
  if [ ! -x "$HOME/.asdf/shims/node" ] && [ -s "$HOME/.asdf/asdf.sh" ]; then
    # shellcheck disable=SC1090
    . "$HOME/.asdf/asdf.sh"
  fi

  prepend_path_if_dir "$HOME/.local/share/mise/shims"
  prepend_path_if_dir "$HOME/.mise/shims"
  if ! command -v node >/dev/null 2>&1 && command -v mise >/dev/null 2>&1; then
    eval "$(mise activate sh)" >/dev/null 2>&1 || true
  fi

  if [ -z "${FNM_DIR:-}" ]; then
    FNM_DIR="$HOME/.local/share/fnm"
  fi
  export FNM_DIR
  prepend_path_if_dir "$FNM_DIR"
  prepend_path_if_dir "$HOME/.fnm"
  if ! command -v node >/dev/null 2>&1 && command -v fnm >/dev/null 2>&1; then
    eval "$(fnm env --shell bash)" >/dev/null 2>&1 || true
    fnm use --silent-if-unchanged >/dev/null 2>&1 || fnm use default >/dev/null 2>&1 || true
  fi

  prepend_path_if_dir "$HOME/.nodenv/bin"
  prepend_path_if_dir "$HOME/.nodenv/shims"
  if ! command -v node >/dev/null 2>&1 && command -v nodenv >/dev/null 2>&1; then
    eval "$(nodenv init -)" >/dev/null 2>&1 || true
  fi

  if [ -z "${NVM_DIR:-}" ]; then
    NVM_DIR="$HOME/.nvm"
  fi
  export NVM_DIR

  if [ -s "$NVM_DIR/nvm.sh" ]; then
    # shellcheck disable=SC1090
    . "$NVM_DIR/nvm.sh"
    if ! command -v node >/dev/null 2>&1 && command -v nvm >/dev/null 2>&1; then
      nvm use --silent default >/dev/null 2>&1 || nvm use --silent node >/dev/null 2>&1 || nvm use --silent --lts >/dev/null 2>&1 || true
    fi
  fi

  if ! command -v node >/dev/null 2>&1 && [ -d "$NVM_DIR/versions/node" ]; then
    for RS3_NODE_BIN in "$NVM_DIR"/versions/node/*/bin; do
      if [ -x "$RS3_NODE_BIN/node" ]; then
        PATH="$RS3_NODE_BIN:$PATH"
        export PATH
      fi
    done
  fi

  command -v node >/dev/null 2>&1 && remote_node_satisfies_engine
}
STATE_KEY="$1"
LAUNCHER_ID="${2:-}"
STATE_DIR="$HOME/.rs3/ssh-launch/$STATE_KEY"
DEFAULT_SERVER_HOME="$HOME/.rs3"
DEFAULT_RUNTIME_FILE="$DEFAULT_SERVER_HOME/userdata/server-runtime.json"
PORT_FILE="$STATE_DIR/port"
PID_FILE="$STATE_DIR/pid"
MANAGED_FILE="$STATE_DIR/managed"
LOG_FILE="$STATE_DIR/server.log"
RUNNER_FILE="$STATE_DIR/run-rs3.sh"
RUNNER_NEXT="$STATE_DIR/run-rs3.next.$$"
LAUNCH_LOCK="$DEFAULT_SERVER_HOME/ssh-launch/.launch.lock"
rs3_claim_guard() {
  if command -v flock >/dev/null 2>&1; then
    flock -n 9
  elif command -v perl >/dev/null 2>&1; then
    # macOS ships Perl but no flock command.
    perl -MFcntl=:flock -e 'flock(STDOUT, LOCK_EX | LOCK_NB) or do {
      exit 1 if $!{EWOULDBLOCK};
      die "Failed to lock $ARGV[0]: $!\n";
    }' "$1" >&9
  else
    RS3_GUARDED=0
  fi
}
RS3_LOCK_HELD=0
RS3_BREAK_HELD=0
rs3_release_lock() {
  if [ "$RS3_LOCK_HELD" = 1 ] && [ "$(cat "$1" 2>/dev/null || true)" = "$$" ]; then
    if [ "$RS3_GUARDED" = 1 ]; then
      rm -f "$1"
    else
      # A waiter with a different PATH may have flock. Keep it from
      # reclaiming our PID while this unguarded unlink is pending.
      : >> "$1.releasing.$$"
      rm -f "$1"
      rm -f "$1.releasing.$$"
    fi
  fi
  RS3_LOCK_HELD=0
  if [ "$RS3_BREAK_HELD" = 1 ]; then
    rm -f "$1.break"
    RS3_BREAK_HELD=0
  fi
  exec 9>&-
}
rs3_pid_alive() {
  case "$1" in "" | 0* | *[!0-9]*) return 1 ;; esac
  kill -0 "$1" 2>/dev/null
}
rs3_acquire_lock() {
  # Keep the guard inode in place. Even if the shell dies mid-release, its
  # rm inherits fd 9 and excludes the next owner until the unlink completes.
  exec 9>>"$1.guard"
  RS3_GUARDED=1
  RS3_LOCK_WAITED=0
  RS3_LOCK_UNOWNED=0
  RS3_BREAK_UNOWNED=0
  RS3_WRITE_FAILURES=0
  while true; do
    RS3_RC=0
    rs3_claim_guard "$1" || RS3_RC=$?
    if [ "$RS3_RC" -gt 1 ]; then exit 1; fi
    # Older launchers serialize stale removal only on .break. Claim it
    # before reading the PID, or leave an abandoned marker in place.
    if [ "$RS3_RC" = 0 ] && [ "$RS3_BREAK_HELD" = 0 ]; then
      if (umask 077; set -C; { printf '%s\n' "$$" || { rm -f "$1.break"; exit 3; }; } >"$1.break") 2>/dev/null; then
        RS3_BREAK_HELD=1
      elif [ "$?" = 3 ] || ! RS3_BREAK_OWNER="$(cat "$1.break" 2>/dev/null)"; then
        RS3_RC=3
        RS3_WRITE_PATH="$1.break"
      elif [ -z "$RS3_BREAK_OWNER" ]; then
        RS3_BREAK_UNOWNED=$((RS3_BREAK_UNOWNED + 1))
        if [ "$RS3_BREAK_UNOWNED" -lt 5 ]; then RS3_RC=1; fi
      else
        RS3_BREAK_UNOWNED=0
        if rs3_pid_alive "$RS3_BREAK_OWNER"; then RS3_RC=1; fi
      fi
    fi
    if [ "$RS3_RC" = 0 ]; then
      if [ "$RS3_GUARDED" = 0 ] && [ "$RS3_BREAK_HELD" = 0 ]; then
        printf 'Cannot safely recover %s.break. If no %s is running, remove %s.break and retry.\n' "$1" "$4" "$1" >&2
        exit 1
      fi
      RS3_UNSAFE=0
      if [ -d "$1" ] && [ ! -L "$1" ] && [ "$4" = installation ]; then
        # Older installers rename pid.tmp to pid and never take the guard.
        RS3_ENTRY=
        if [ -e "$1/pid" ]; then RS3_ENTRY=pid
        elif [ -e "$1/pid.tmp" ]; then RS3_ENTRY=pid.tmp
        fi
        RS3_OWNER=
        RS3_STALE=0
        if [ -n "$RS3_ENTRY" ] && { [ ! -f "$1/$RS3_ENTRY" ] ||
          ! RS3_OWNER="$(cat "$1/$RS3_ENTRY" 2>/dev/null)" || rs3_pid_alive "$RS3_OWNER"; }; then
          RS3_LOCK_UNOWNED=0
        elif [ "$RS3_ENTRY" != pid ]; then
          RS3_LOCK_UNOWNED=$((RS3_LOCK_UNOWNED + 1))
          if [ "$RS3_LOCK_UNOWNED" -ge 5 ]; then RS3_STALE=1; fi
        else
          RS3_LOCK_UNOWNED=0
          case "$RS3_OWNER" in "" | 0* | *[!0-9]*) ;; *) RS3_STALE=1 ;; esac
        fi
        if [ "$RS3_STALE" = 1 ]; then
          if [ "$RS3_GUARDED" = 0 ]; then
            RS3_UNSAFE=1
          else
            # Pin the directory across the reread and unlink. A replacement
            # directory keeps its own pid, and rmdir refuses a late publication.
            (
              cd "$1" 2>/dev/null || exit 0
              if [ "$RS3_ENTRY" != pid ] && [ -e pid ]; then exit 0; fi
              if [ -f "$RS3_ENTRY" ] && RS3_CURRENT_OWNER="$(cat "$RS3_ENTRY" 2>/dev/null)" &&
                [ "$RS3_CURRENT_OWNER" = "$RS3_OWNER" ] && ! rs3_pid_alive "$RS3_CURRENT_OWNER"; then
                rm -f "$RS3_ENTRY"
              fi
              if [ . -ef "$1" ]; then rmdir "$1" 2>/dev/null || true; fi
            )
          fi
        fi
      elif [ -f "$1" ] && RS3_OWNER="$(cat "$1" 2>/dev/null)"; then
        if [ -z "$RS3_OWNER" ]; then
          RS3_LOCK_UNOWNED=$((RS3_LOCK_UNOWNED + 1))
        else
          RS3_LOCK_UNOWNED=0
        fi
        if { [ -n "$RS3_OWNER" ] || [ "$RS3_LOCK_UNOWNED" -ge 5 ]; } && ! rs3_pid_alive "$RS3_OWNER"; then
          if [ "$RS3_GUARDED" = 0 ] || [ -e "$1.releasing.$RS3_OWNER" ]; then RS3_UNSAFE=1; fi
          if ! RS3_CURRENT_OWNER="$(cat "$1" 2>/dev/null)" || [ "$RS3_CURRENT_OWNER" != "$RS3_OWNER" ]; then
            RS3_UNSAFE=0
          elif [ "$RS3_UNSAFE" = 0 ] && [ "$4" = installation ]; then
            # Old installers can replace the file without taking either guard.
            # Update the opened inode only. Trailing newlines cover a longer old PID.
            if [ ! -L "$1" ] && (
              [ "$(cat "$1" 2>/dev/null)" = "$RS3_OWNER" ] || exit 1
              printf '%s\n\n\n\n\n\n\n\n\n\n' "$$" >&8 || exit 3
            ) 8<>"$1"; then
              if [ "$(cat "$1" 2>/dev/null)" = "$$" ]; then
                RS3_LOCK_HELD=1
                return 0
              fi
            elif [ "$?" = 3 ]; then
              RS3_RC=3
              RS3_WRITE_PATH="$1"
            fi
          elif [ "$RS3_UNSAFE" = 0 ]; then
            rm -f "$1"
          fi
        fi
      else
        RS3_LOCK_UNOWNED=0
      fi
      if [ "$RS3_UNSAFE" = 1 ]; then
        printf 'Cannot safely recover %s. If no %s is running, remove %s and retry.\n' "$1" "$4" "$1" >&2
        exit 1
      fi
      # Desktop also claims the PID file with exclusive create.
      if [ ! -e "$1" ]; then
        if (umask 077; set -C; { printf '%s\n' "$$" || exit 3; } >"$1") 2>/dev/null; then
          RS3_LOCK_HELD=1
          return 0
        elif [ "$?" = 3 ]; then
          if [ "$RS3_GUARDED" = 0 ]; then
            printf 'Failed to write lock %s. If no %s is running, remove %s and retry.\n' "$1" "$4" "$1" >&2
            exit 1
          fi
          rm -f "$1"
          RS3_RC=3
        elif [ ! -e "$1" ]; then
          RS3_RC=3
        fi
        RS3_WRITE_PATH="$1"
      fi
    fi
    if [ "$RS3_RC" = 3 ]; then
      RS3_WRITE_FAILURES=$((RS3_WRITE_FAILURES + 1))
      if [ "$RS3_WRITE_FAILURES" -gt 5 ] || [ "$RS3_LOCK_WAITED" -ge "$2" ]; then
        printf 'Failed to write lock %s.\n' "$RS3_WRITE_PATH" >&2
        exit 1
      fi
    fi
    if [ "$RS3_LOCK_WAITED" -ge "$2" ]; then break; fi
    sleep 1
    RS3_LOCK_WAITED=$((RS3_LOCK_WAITED + 1))
  done
  printf 'Another %s %s has held %s for too long.\n' "$3" "$4" "$1" >&2
  exit 1
}
if [ -L "$HOME/.rs3" ] && [ ! -e "$HOME/.rs3" ]; then
  (cd "$HOME" && mkdir -p "$(readlink .rs3)")
fi
mkdir -p "$STATE_DIR"
# The state directory and log are for their owner only. A umask set here would reach the server.
chmod 700 "$STATE_DIR"
cleanup_launch() {
  rm -f "$RUNNER_NEXT"
  rs3_release_lock "$LAUNCH_LOCK"
}
trap cleanup_launch EXIT
# A dropped SSH session signals the launch (PIPE on its next write); exit so
# the lock is released.
trap 'exit 1' HUP INT PIPE TERM
cat >"$RUNNER_NEXT" <<'SH'
#!/bin/sh
set -eu
prepend_path_if_dir() {
  if [ -d "$1" ]; then
    case ":$PATH:" in
      *":$1:"*) ;;
      *) PATH="$1:$PATH" ;;
    esac
  fi
}

remote_node_satisfies_engine() {
  RS3_NODE_ENGINE_RANGE=''
  if [ -z "$RS3_NODE_ENGINE_RANGE" ]; then
    return 0
  fi
  node - "$RS3_NODE_ENGINE_RANGE" <<'NODE'
function satisfiesSemverRange(rawVersion, range) {
    const normalizedVersion = String(rawVersion).trim().replace(/^v/, "");
    const versionMatch = normalizedVersion.match(
      /^(\d+)(?:\.(\d+))?(?:\.(\d+)(?:\.\d+)?)?(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/,
    );
    if (!versionMatch) {
      return false;
    }

    const version = {
      major: Number(versionMatch[1]),
      minor: Number(versionMatch[2] || 0),
      patch: Number(versionMatch[3] || 0),
    };

    return range.split("||").some((group) => {
      const comparators = group
        .trim()
        .replace(/(\^|>=|>|<=|<|=)\s+(?=v?\d)/g, "$1")
        .split(/\s+/)
        .filter(Boolean);
      if (comparators.length === 0) {
        return false;
      }
      return comparators.every((comparator) => {
        const match = comparator.trim().match(/^(\^|>=|>|<=|<|=)?\s*v?(\d+(?:\.\d+){0,2})$/);
        if (!match) {
          return false;
        }
        const targetVersion = match[2];
        if (targetVersion === undefined) {
          return false;
        }
        const targetMatch = targetVersion.match(/^(\d+)(?:\.(\d+))?(?:\.(\d+))?$/);
        if (!targetMatch) {
          return false;
        }
        const target = {
          major: Number(targetMatch[1]),
          minor: Number(targetMatch[2] || 0),
          patch: Number(targetMatch[3] || 0),
        };
        const compared =
          version.major !== target.major
            ? version.major > target.major
              ? 1
              : -1
            : version.minor !== target.minor
              ? version.minor > target.minor
                ? 1
                : -1
              : version.patch !== target.patch
                ? version.patch > target.patch
                  ? 1
                  : -1
                : 0;
        const operator = match[1] || "=";
        switch (operator) {
          case "^":
            if (compared < 0) {
              return false;
            }
            if (target.major > 0 || targetMatch[2] === undefined) {
              return version.major === target.major;
            }
            if (target.minor > 0 || targetMatch[3] === undefined) {
              return version.major === 0 && version.minor === target.minor;
            }
            return version.major === 0 && version.minor === 0 && version.patch === target.patch;
          case ">=":
            return compared >= 0;
          case ">":
            return compared > 0;
          case "<=":
            return compared <= 0;
          case "<":
            return compared < 0;
          case "=":
            return compared === 0;
          default:
            return false;
        }
      });
    });
  }
(function remoteNodeEngineCheckMain() {
  const range = process.argv[2] || "";
  const rawVersion =
    process.versions && process.versions.node ? process.versions.node : process.version;

  if (!satisfiesSemverRange(rawVersion, range)) {
    process.stderr.write(
      "Remote node " + rawVersion + " does not satisfy required range " + range + ".\n",
    );
    process.exit(1);
  }
})();
NODE
}

ensure_remote_node_path() {
  if command -v node >/dev/null 2>&1 && remote_node_satisfies_engine >/dev/null 2>&1; then
    return 0
  fi

  prepend_path_if_dir "$HOME/.local/bin"
  prepend_path_if_dir "$HOME/bin"
  prepend_path_if_dir "/opt/homebrew/bin"
  prepend_path_if_dir "/home/linuxbrew/.linuxbrew/bin"
  prepend_path_if_dir "/usr/local/bin"
  prepend_path_if_dir "/usr/bin"
  prepend_path_if_dir "/bin"

  if [ -z "${VOLTA_HOME:-}" ]; then
    VOLTA_HOME="$HOME/.volta"
  fi
  export VOLTA_HOME
  prepend_path_if_dir "$VOLTA_HOME/bin"

  prepend_path_if_dir "$HOME/.asdf/shims"
  prepend_path_if_dir "$HOME/.asdf/bin"
  if [ ! -x "$HOME/.asdf/shims/node" ] && [ -s "$HOME/.asdf/asdf.sh" ]; then
    # shellcheck disable=SC1090
    . "$HOME/.asdf/asdf.sh"
  fi

  prepend_path_if_dir "$HOME/.local/share/mise/shims"
  prepend_path_if_dir "$HOME/.mise/shims"
  if ! command -v node >/dev/null 2>&1 && command -v mise >/dev/null 2>&1; then
    eval "$(mise activate sh)" >/dev/null 2>&1 || true
  fi

  if [ -z "${FNM_DIR:-}" ]; then
    FNM_DIR="$HOME/.local/share/fnm"
  fi
  export FNM_DIR
  prepend_path_if_dir "$FNM_DIR"
  prepend_path_if_dir "$HOME/.fnm"
  if ! command -v node >/dev/null 2>&1 && command -v fnm >/dev/null 2>&1; then
    eval "$(fnm env --shell bash)" >/dev/null 2>&1 || true
    fnm use --silent-if-unchanged >/dev/null 2>&1 || fnm use default >/dev/null 2>&1 || true
  fi

  prepend_path_if_dir "$HOME/.nodenv/bin"
  prepend_path_if_dir "$HOME/.nodenv/shims"
  if ! command -v node >/dev/null 2>&1 && command -v nodenv >/dev/null 2>&1; then
    eval "$(nodenv init -)" >/dev/null 2>&1 || true
  fi

  if [ -z "${NVM_DIR:-}" ]; then
    NVM_DIR="$HOME/.nvm"
  fi
  export NVM_DIR

  if [ -s "$NVM_DIR/nvm.sh" ]; then
    # shellcheck disable=SC1090
    . "$NVM_DIR/nvm.sh"
    if ! command -v node >/dev/null 2>&1 && command -v nvm >/dev/null 2>&1; then
      nvm use --silent default >/dev/null 2>&1 || nvm use --silent node >/dev/null 2>&1 || nvm use --silent --lts >/dev/null 2>&1 || true
    fi
  fi

  if ! command -v node >/dev/null 2>&1 && [ -d "$NVM_DIR/versions/node" ]; then
    for RS3_NODE_BIN in "$NVM_DIR"/versions/node/*/bin; do
      if [ -x "$RS3_NODE_BIN/node" ]; then
        PATH="$RS3_NODE_BIN:$PATH"
        export PATH
      fi
    done
  fi

  command -v node >/dev/null 2>&1 && remote_node_satisfies_engine
}
RS3_NODE_SCRIPT_PATH=''
if [ -n "$RS3_NODE_SCRIPT_PATH" ]; then
  # Dev mode: a source checkout on the remote. This is the only path that
  # needs Node, so Node discovery runs here and nowhere else.
  ensure_remote_node_path || true
  if ! command -v node >/dev/null 2>&1; then
    printf 'Remote host is missing node on PATH. Install Node or configure a supported version manager for non-interactive shells.\n' >&2
    exit 1
  fi
  exec node "$RS3_NODE_SCRIPT_PATH" "$@"
fi
RS3_ARCHIVE_VERSION='0.0.0-rs3version'
if [ -z "$RS3_ARCHIVE_VERSION" ]; then
  printf 'No rs3 release version was provided for the remote runtime.\n' >&2
  exit 1
fi
RS3_SYSTEM_EXECUTABLE="$(command -v rs3 2>/dev/null || true)"
if [ -n "$RS3_SYSTEM_EXECUTABLE" ] && RS3_SYSTEM_VERSION="$("$RS3_SYSTEM_EXECUTABLE" --version 2>/dev/null)" && [ "$RS3_SYSTEM_VERSION" = "rs3 v$RS3_ARCHIVE_VERSION" ]; then
  # A matching host-provided runtime supports platforms such as musl Linux,
  # where the portable release archive cannot run.
  exec "$RS3_SYSTEM_EXECUTABLE" "$@"
fi
# Self-contained release archive: no Node, npm, or compiler on the remote.
# Unpacked into the pinned-runtime layout so `rs3 service install` reuses it.
RS3_RELEASE_BASE_URL='http://rs3.release.base'
RS3_RELEASE_BASE_URL_SHOWN='http://rs3.release.base'
RS3_RUNTIME_DIR="$HOME/.rs3/runtime/versions/$RS3_ARCHIVE_VERSION"
rs3_runtime_ready() {
  [ -x "$RS3_RUNTIME_DIR/rs3" ] && [ "$(cat "$RS3_RUNTIME_DIR/.install-complete" 2>/dev/null)" = "$RS3_ARCHIVE_VERSION" ]
}
if rs3_runtime_ready; then exec "$RS3_RUNTIME_DIR/rs3" "$@"; fi
if [ -n '' ]; then
  if [ -n "$RS3_SYSTEM_EXECUTABLE" ]; then exec "$RS3_SYSTEM_EXECUTABLE" "$@"; fi
  if [ -x "$HOME/.rs3/bin/rs3" ]; then exec "$HOME/.rs3/bin/rs3" "$@"; fi
  printf 'rs3 is not installed for this user.\n' >&2
  exit 1
fi
mkdir -p "$HOME/.rs3/runtime/versions"
RS3_LOCK="$HOME/.rs3/runtime/versions/.$RS3_ARCHIVE_VERSION.install.lock"
RS3_UPLOAD="$HOME/.rs3/runtime/versions/.$RS3_ARCHIVE_VERSION.upload.tar.gz"
RS3_UPLOAD_SHA256='0000rs3uploadsha256'
RS3_STAGING=
rs3_claim_guard() {
  if command -v flock >/dev/null 2>&1; then
    flock -n 9
  elif command -v perl >/dev/null 2>&1; then
    # macOS ships Perl but no flock command.
    perl -MFcntl=:flock -e 'flock(STDOUT, LOCK_EX | LOCK_NB) or do {
      exit 1 if $!{EWOULDBLOCK};
      die "Failed to lock $ARGV[0]: $!\n";
    }' "$1" >&9
  else
    RS3_GUARDED=0
  fi
}
RS3_LOCK_HELD=0
RS3_BREAK_HELD=0
rs3_release_lock() {
  if [ "$RS3_LOCK_HELD" = 1 ] && [ "$(cat "$1" 2>/dev/null || true)" = "$$" ]; then
    if [ "$RS3_GUARDED" = 1 ]; then
      rm -f "$1"
    else
      # A waiter with a different PATH may have flock. Keep it from
      # reclaiming our PID while this unguarded unlink is pending.
      : >> "$1.releasing.$$"
      rm -f "$1"
      rm -f "$1.releasing.$$"
    fi
  fi
  RS3_LOCK_HELD=0
  if [ "$RS3_BREAK_HELD" = 1 ]; then
    rm -f "$1.break"
    RS3_BREAK_HELD=0
  fi
  exec 9>&-
}
rs3_pid_alive() {
  case "$1" in "" | 0* | *[!0-9]*) return 1 ;; esac
  kill -0 "$1" 2>/dev/null
}
rs3_acquire_lock() {
  # Keep the guard inode in place. Even if the shell dies mid-release, its
  # rm inherits fd 9 and excludes the next owner until the unlink completes.
  exec 9>>"$1.guard"
  RS3_GUARDED=1
  RS3_LOCK_WAITED=0
  RS3_LOCK_UNOWNED=0
  RS3_BREAK_UNOWNED=0
  RS3_WRITE_FAILURES=0
  while true; do
    RS3_RC=0
    rs3_claim_guard "$1" || RS3_RC=$?
    if [ "$RS3_RC" -gt 1 ]; then exit 1; fi
    # Older launchers serialize stale removal only on .break. Claim it
    # before reading the PID, or leave an abandoned marker in place.
    if [ "$RS3_RC" = 0 ] && [ "$RS3_BREAK_HELD" = 0 ]; then
      if (umask 077; set -C; { printf '%s\n' "$$" || { rm -f "$1.break"; exit 3; }; } >"$1.break") 2>/dev/null; then
        RS3_BREAK_HELD=1
      elif [ "$?" = 3 ] || ! RS3_BREAK_OWNER="$(cat "$1.break" 2>/dev/null)"; then
        RS3_RC=3
        RS3_WRITE_PATH="$1.break"
      elif [ -z "$RS3_BREAK_OWNER" ]; then
        RS3_BREAK_UNOWNED=$((RS3_BREAK_UNOWNED + 1))
        if [ "$RS3_BREAK_UNOWNED" -lt 5 ]; then RS3_RC=1; fi
      else
        RS3_BREAK_UNOWNED=0
        if rs3_pid_alive "$RS3_BREAK_OWNER"; then RS3_RC=1; fi
      fi
    fi
    if [ "$RS3_RC" = 0 ]; then
      if [ "$RS3_GUARDED" = 0 ] && [ "$RS3_BREAK_HELD" = 0 ]; then
        printf 'Cannot safely recover %s.break. If no %s is running, remove %s.break and retry.\n' "$1" "$4" "$1" >&2
        exit 1
      fi
      RS3_UNSAFE=0
      if [ -d "$1" ] && [ ! -L "$1" ] && [ "$4" = installation ]; then
        # Older installers rename pid.tmp to pid and never take the guard.
        RS3_ENTRY=
        if [ -e "$1/pid" ]; then RS3_ENTRY=pid
        elif [ -e "$1/pid.tmp" ]; then RS3_ENTRY=pid.tmp
        fi
        RS3_OWNER=
        RS3_STALE=0
        if [ -n "$RS3_ENTRY" ] && { [ ! -f "$1/$RS3_ENTRY" ] ||
          ! RS3_OWNER="$(cat "$1/$RS3_ENTRY" 2>/dev/null)" || rs3_pid_alive "$RS3_OWNER"; }; then
          RS3_LOCK_UNOWNED=0
        elif [ "$RS3_ENTRY" != pid ]; then
          RS3_LOCK_UNOWNED=$((RS3_LOCK_UNOWNED + 1))
          if [ "$RS3_LOCK_UNOWNED" -ge 5 ]; then RS3_STALE=1; fi
        else
          RS3_LOCK_UNOWNED=0
          case "$RS3_OWNER" in "" | 0* | *[!0-9]*) ;; *) RS3_STALE=1 ;; esac
        fi
        if [ "$RS3_STALE" = 1 ]; then
          if [ "$RS3_GUARDED" = 0 ]; then
            RS3_UNSAFE=1
          else
            # Pin the directory across the reread and unlink. A replacement
            # directory keeps its own pid, and rmdir refuses a late publication.
            (
              cd "$1" 2>/dev/null || exit 0
              if [ "$RS3_ENTRY" != pid ] && [ -e pid ]; then exit 0; fi
              if [ -f "$RS3_ENTRY" ] && RS3_CURRENT_OWNER="$(cat "$RS3_ENTRY" 2>/dev/null)" &&
                [ "$RS3_CURRENT_OWNER" = "$RS3_OWNER" ] && ! rs3_pid_alive "$RS3_CURRENT_OWNER"; then
                rm -f "$RS3_ENTRY"
              fi
              if [ . -ef "$1" ]; then rmdir "$1" 2>/dev/null || true; fi
            )
          fi
        fi
      elif [ -f "$1" ] && RS3_OWNER="$(cat "$1" 2>/dev/null)"; then
        if [ -z "$RS3_OWNER" ]; then
          RS3_LOCK_UNOWNED=$((RS3_LOCK_UNOWNED + 1))
        else
          RS3_LOCK_UNOWNED=0
        fi
        if { [ -n "$RS3_OWNER" ] || [ "$RS3_LOCK_UNOWNED" -ge 5 ]; } && ! rs3_pid_alive "$RS3_OWNER"; then
          if [ "$RS3_GUARDED" = 0 ] || [ -e "$1.releasing.$RS3_OWNER" ]; then RS3_UNSAFE=1; fi
          if ! RS3_CURRENT_OWNER="$(cat "$1" 2>/dev/null)" || [ "$RS3_CURRENT_OWNER" != "$RS3_OWNER" ]; then
            RS3_UNSAFE=0
          elif [ "$RS3_UNSAFE" = 0 ] && [ "$4" = installation ]; then
            # Old installers can replace the file without taking either guard.
            # Update the opened inode only. Trailing newlines cover a longer old PID.
            if [ ! -L "$1" ] && (
              [ "$(cat "$1" 2>/dev/null)" = "$RS3_OWNER" ] || exit 1
              printf '%s\n\n\n\n\n\n\n\n\n\n' "$$" >&8 || exit 3
            ) 8<>"$1"; then
              if [ "$(cat "$1" 2>/dev/null)" = "$$" ]; then
                RS3_LOCK_HELD=1
                return 0
              fi
            elif [ "$?" = 3 ]; then
              RS3_RC=3
              RS3_WRITE_PATH="$1"
            fi
          elif [ "$RS3_UNSAFE" = 0 ]; then
            rm -f "$1"
          fi
        fi
      else
        RS3_LOCK_UNOWNED=0
      fi
      if [ "$RS3_UNSAFE" = 1 ]; then
        printf 'Cannot safely recover %s. If no %s is running, remove %s and retry.\n' "$1" "$4" "$1" >&2
        exit 1
      fi
      # Desktop also claims the PID file with exclusive create.
      if [ ! -e "$1" ]; then
        if (umask 077; set -C; { printf '%s\n' "$$" || exit 3; } >"$1") 2>/dev/null; then
          RS3_LOCK_HELD=1
          return 0
        elif [ "$?" = 3 ]; then
          if [ "$RS3_GUARDED" = 0 ]; then
            printf 'Failed to write lock %s. If no %s is running, remove %s and retry.\n' "$1" "$4" "$1" >&2
            exit 1
          fi
          rm -f "$1"
          RS3_RC=3
        elif [ ! -e "$1" ]; then
          RS3_RC=3
        fi
        RS3_WRITE_PATH="$1"
      fi
    fi
    if [ "$RS3_RC" = 3 ]; then
      RS3_WRITE_FAILURES=$((RS3_WRITE_FAILURES + 1))
      if [ "$RS3_WRITE_FAILURES" -gt 5 ] || [ "$RS3_LOCK_WAITED" -ge "$2" ]; then
        printf 'Failed to write lock %s.\n' "$RS3_WRITE_PATH" >&2
        exit 1
      fi
    fi
    if [ "$RS3_LOCK_WAITED" -ge "$2" ]; then break; fi
    sleep 1
    RS3_LOCK_WAITED=$((RS3_LOCK_WAITED + 1))
  done
  printf 'Another %s %s has held %s for too long.\n' "$3" "$4" "$1" >&2
  exit 1
}
rs3_cleanup_install() {
  if [ -n "$RS3_STAGING" ]; then rm -rf "$RS3_STAGING"; fi
  rs3_release_lock "$RS3_LOCK"
}
trap rs3_cleanup_install EXIT
trap 'exit 1' HUP INT PIPE TERM
rs3_acquire_lock "$RS3_LOCK" 360 "rs3 $RS3_ARCHIVE_VERSION" installation
if ! rs3_runtime_ready; then
  # Keep aligned with CLI_ARCHIVE_PLATFORM_KEYS in packages/shared/src/cliRelease.ts.
  case "$(uname -s) $(uname -m)" in
    "Darwin arm64") RS3_PLATFORM_KEY="darwin-arm64" ;;
    "Linux arm64" | "Linux aarch64") RS3_PLATFORM_KEY="linux-arm64" ;;
    "Linux x86_64" | "Linux amd64") RS3_PLATFORM_KEY="linux-x64" ;;
    *) printf 'Remote host %s has no rs3 release archive.\n' "$(uname -s) $(uname -m)" >&2; exit 1 ;;
  esac
  if [ "$RS3_PLATFORM_KEY" != linux-x64 ]; then RS3_UPLOAD_SHA256=; fi
  if [ -z "$RS3_UPLOAD_SHA256" ] && [ -z "$RS3_RELEASE_BASE_URL" ]; then
    printf 'Install rs3 %s on the remote or set RS3_RELEASE_BASE_URL on the client.\n' "$RS3_ARCHIVE_VERSION" >&2
    exit 1
  fi
  RS3_ARCHIVE="rs3-$RS3_ARCHIVE_VERSION-$RS3_PLATFORM_KEY.tar.gz"
  if ! command -v tar >/dev/null 2>&1; then
    printf 'Remote host needs tar to unpack %s. Install tar on it and try again.\n' "$RS3_ARCHIVE" >&2
    exit 1
  fi
  if [ -n "$RS3_UPLOAD_SHA256" ] && [ ! -f "$RS3_UPLOAD" ]; then
    printf 'RS3_UPLOAD_NEEDED: this host is waiting for %s from the app.\n' "$RS3_ARCHIVE" >&2
    exit 1
  fi
  RS3_STAGING="$(mktemp -d "$HOME/.rs3/runtime/versions/.staging-XXXXXX")"
  rs3_fetch() {
    if command -v curl >/dev/null 2>&1; then curl -fsSL --connect-timeout 30 --max-time "$3" "$1" -o "$2"
    elif command -v wget >/dev/null 2>&1; then wget -q --timeout=30 --tries=1 "$1" -O "$2"
    else printf 'Remote host needs curl or wget to download %s.\n' "$RS3_ARCHIVE" >&2; exit 1
    fi || {
      printf 'Could not download rs3 %s from %s. If this host cannot reach it, install rs3 %s on it from a local archive (RS3_VERSION=%s; RS3_RELEASE_BASE_URL selects a mirror).\n' "$RS3_ARCHIVE_VERSION" "$RS3_RELEASE_BASE_URL_SHOWN" "$RS3_ARCHIVE_VERSION" "$RS3_ARCHIVE_VERSION" >&2
      exit 1
    }
  }
  if [ -n "$RS3_UPLOAD_SHA256" ]; then
    # Taken out of the way first, so a damaged upload is sent again and not found again.
    mv "$RS3_UPLOAD" "$RS3_STAGING/$RS3_ARCHIVE"
    RS3_EXPECTED="$RS3_UPLOAD_SHA256"
  else
    rs3_fetch "$RS3_RELEASE_BASE_URL/v$RS3_ARCHIVE_VERSION/SHA256SUMS" "$RS3_STAGING/SHA256SUMS" 30
    rs3_fetch "$RS3_RELEASE_BASE_URL/v$RS3_ARCHIVE_VERSION/$RS3_ARCHIVE" "$RS3_STAGING/$RS3_ARCHIVE" 240
    RS3_EXPECTED="$(grep " \*\{0,1\}$RS3_ARCHIVE$" "$RS3_STAGING/SHA256SUMS" | cut -d' ' -f1)"
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    RS3_ACTUAL="$(sha256sum < "$RS3_STAGING/$RS3_ARCHIVE" | cut -d' ' -f1)"
  else
    RS3_ACTUAL="$(shasum -a 256 < "$RS3_STAGING/$RS3_ARCHIVE" | cut -d' ' -f1)"
  fi
  if [ -z "$RS3_EXPECTED" ] || [ "$RS3_ACTUAL" != "$RS3_EXPECTED" ]; then
    printf 'Checksum mismatch for %s.\n' "$RS3_ARCHIVE" >&2; exit 1
  fi
  if ! RS3_TAR_ERROR="$(tar -xzf "$RS3_STAGING/$RS3_ARCHIVE" -C "$RS3_STAGING" --strip-components=1 2>&1)"; then
    # Some tars (BusyBox) gunzip internally, so gzip is only blamed once extraction fails.
    if command -v gzip >/dev/null 2>&1; then printf '%s\n' "$RS3_TAR_ERROR" >&2
    else printf 'Remote host needs gzip to unpack %s. Install gzip on it and try again.\n' "$RS3_ARCHIVE" >&2
    fi
    exit 1
  fi
  rm -f "$RS3_STAGING/$RS3_ARCHIVE" "$RS3_STAGING/SHA256SUMS"
  # Prove the binary runs here (libc, arch) before marking it ready, or every
  # later launch would exec a broken install instead of retrying.
  if ! "$RS3_STAGING/rs3" --version >/dev/null 2>&1; then
    printf 'The rs3 %s executable does not run on this host.\n' "$RS3_ARCHIVE_VERSION" >&2; exit 1
  fi
  printf '%s\n' "$RS3_ARCHIVE_VERSION" > "$RS3_STAGING/.install-complete"
  rm -rf "$RS3_RUNTIME_DIR"
  mv "$RS3_STAGING" "$RS3_RUNTIME_DIR"
  # Cut-off uploads: sshd can take hours to notice a dead connection, and a reboot leaves the file.
  rm -f "$HOME/.rs3/runtime/versions/.$RS3_ARCHIVE_VERSION.upload-"*
fi
rs3_release_lock "$RS3_LOCK"
trap - EXIT HUP INT PIPE TERM
exec "$RS3_RUNTIME_DIR/rs3" "$@"
SH
chmod 700 "$RUNNER_NEXT"
RS3_ARCHIVE_MODE=1
if [ "$RS3_ARCHIVE_MODE" = "1" ]; then
  # The archive ships the helpers below inside the executable; the remote
  # needs no Node at all. Resolving the runner once here also downloads the
  # archive before the port and readiness probes rely on it.
  "$RUNNER_NEXT" --version >/dev/null
elif ! ensure_remote_node_path; then
  if ! command -v node >/dev/null 2>&1; then
    printf 'Remote host is missing node on PATH. Install Node or configure a supported version manager for non-interactive shells.\n' >&2
  fi
  exit 1
fi
# Hold the home lock until the server is recorded and ready for other launches to reuse.
rs3_acquire_lock "$LAUNCH_LOCK" 268 "rs3 server" launch
mv "$RUNNER_NEXT" "$RUNNER_FILE"
# Desktops with the same connection details share this record. A server
# another desktop launched is only borrowed: it is neither replaced nor
# claimed here, and that desktop's ID stays on record.
RECORDED_LAUNCHER="$(cat "$STATE_DIR/launcher" 2>/dev/null || true)"
FOREIGN_LAUNCHER=0
if [ -n "$LAUNCHER_ID" ] && [ -n "$RECORDED_LAUNCHER" ] && [ "$RECORDED_LAUNCHER" != "$LAUNCHER_ID" ]; then
  FOREIGN_LAUNCHER=1
elif [ -n "$LAUNCHER_ID" ]; then
  printf '%s\n' "$LAUNCHER_ID" >"$STATE_DIR/launcher"
fi
pick_port() {
  if [ "$RS3_ARCHIVE_MODE" = "1" ]; then
    "$RUNNER_FILE" __ssh-helper pick-port "$PORT_FILE" "4773" "200"
    return
  fi
  node - "$PORT_FILE" "4773" "200" <<'NODE'
const fs = require("node:fs");
const net = require("node:net");
const filePath = process.argv[2] ?? "";
const defaultPort = Number.parseInt(process.argv[3] ?? "", 10);
const scanWindow = Number.parseInt(process.argv[4] ?? "", 10);
const raw = fs.existsSync(filePath) ? fs.readFileSync(filePath, "utf8").trim() : "";
const preferred = Number.parseInt(raw, 10);
const start = Number.isInteger(preferred) ? preferred : defaultPort;
const end = start + scanWindow;

function canBind(port) {
  return new Promise((resolve) => {
    const server = net.createServer();
    server.unref();
    server.once("error", () => resolve(false));
    server.listen(port, "127.0.0.1", () => {
      server.close((error) => resolve(!error));
    });
  });
}

// macOS lets the bind above succeed while another process listens on
// *:<port>, so also skip any port that already answers on loopback.
function answersOnLoopback(port) {
  return new Promise((resolve) => {
    const socket = net.connect({ port, host: "127.0.0.1" });
    socket.setTimeout(1000);
    socket.once("connect", () => {
      socket.destroy();
      resolve(true);
    });
    socket.once("timeout", () => {
      socket.destroy();
      resolve(true);
    });
    socket.once("error", () => resolve(false));
  });
}

(async () => {
  for (let port = start; port < end; port += 1) {
    const available = (await canBind(port)) && !(await answersOnLoopback(port));
    if (available) {
      process.stdout.write(String(port));
      return;
    }
  }
  process.exit(1);
})().catch(() => process.exit(1));
NODE
}
wait_ready() {
  if [ "$RS3_ARCHIVE_MODE" = "1" ]; then
    "$RUNNER_FILE" __ssh-helper wait-ready "$REMOTE_PORT" "$1" "1000" "$REMOTE_HOST"
    return
  fi
  node - "$REMOTE_PORT" "$1" "1000" "$REMOTE_HOST" <<'NODE'
const http = require("node:http");
const port = Number.parseInt(process.argv[2] ?? "", 10);
const timeoutMs = Number.parseInt(process.argv[3] ?? "", 10);
const probeTimeoutMs = Number.parseInt(process.argv[4] ?? "", 10);
const host = process.argv[5] || "127.0.0.1";
if (!Number.isInteger(port) || !Number.isInteger(timeoutMs) || !Number.isInteger(probeTimeoutMs)) {
  process.exit(1);
}
const deadline = Date.now() + timeoutMs;

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function probe() {
  return new Promise((resolve) => {
    const request = http.get(
      {
        hostname: host,
        port,
        path: "/",
        timeout: probeTimeoutMs,
      },
      (response) => {
        response.resume();
        response.once("end", () => {
          resolve(response.statusCode >= 200 && response.statusCode < 300 ? "ready" : "not-ready");
        });
        response.once("close", () => resolve("not-ready"));
      },
    );
    request.once("timeout", () => {
      request.destroy();
      resolve("not-ready");
    });
    request.once("error", (error) => resolve(error?.code === "ECONNREFUSED" ? "refused" : "not-ready"));
  });
}

(async () => {
  let refusedOnly = true;
  while (Date.now() < deadline) {
    const result = await probe();
    if (result === "ready") {
      process.exit(0);
    }
    refusedOnly &&= result === "refused";
    await sleep(100);
  }
  process.exit(refusedOnly ? 2 : 1);
})().catch(() => process.exit(1));
NODE
}
wait_for_pid_exit() {
  PID_TO_WAIT="$1"
  WAIT_COUNT=0
  while kill -0 "$PID_TO_WAIT" 2>/dev/null && [ "$WAIT_COUNT" -lt 20 ]; do
    WAIT_COUNT=$((WAIT_COUNT + 1))
    sleep 0.1
  done
}
# kill -0 also succeeds for a server that exited but was not reaped yet, so
# a zombie does not count as running. Without ps to tell, trust kill -0.
server_running() {
  [ -n "$1" ] && kill -0 "$1" 2>/dev/null || return 1
  case "$(ps -o stat= -p "$1" 2>/dev/null || true)" in
    *Z*) return 1 ;;
  esac
}
# Only a fresh launch owns this log. A migration can take minutes before HTTP starts.
server_migrating() {
  server_running "$REMOTE_PID" &&
    grep -Fq -e 'Running database migrations' -e 'Upgrading database' "$LOG_FILE" &&
    ! grep -Fq 'Migrations ran successfully' "$LOG_FILE"
}
wait_for_new_server() {
  wait_ready "60000" && return 0
  server_migrating && wait_ready "120000"
}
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
# The server publishes its runtime record only after it answers, so one that
# has published and now refuses every connection has closed its listener to
# shut down; a starting server has not published yet. Exit 2 means refused.
# READY_STATUS 0 means it just answered, so reuse need not wait again.
managed_server_stopping() {
  READY_STATUS=1
  [ "$DEFAULT_RUNTIME_PID" = "$REMOTE_PID" ] || return 1
  READY_STATUS=0
  wait_ready "2000" || READY_STATUS=$?
  [ "$READY_STATUS" -eq 2 ]
}
# Both are SQLite locks the OS drops with their holder: a server holds
# server-owner.sqlite, and a boot service holds service-serving.lock from
# before it starts a server until it stops or idles behind another server.
home_owned() {
  if [ "$RS3_ARCHIVE_MODE" = "1" ]; then
    "$RUNNER_FILE" __ssh-helper home-owned "$DEFAULT_SERVER_HOME" 2>/dev/null
    return
  fi
  node - "$DEFAULT_SERVER_HOME" 2>/dev/null <<'NODE'
const fs = require("node:fs");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");
const held = (file) => {
  if (!fs.existsSync(file)) return false;
  const db = new DatabaseSync(file);
  try {
    db.exec("PRAGMA busy_timeout = 0; BEGIN EXCLUSIVE;");
    return false;
  } catch (error) {
    return error?.errcode === 5;
  } finally {
    db.close();
  }
};
const home = process.argv[2];
process.exitCode =
  held(path.join(home, "runtime", "service-serving.lock")) ||
  held(path.join(home, "userdata", "server-owner.sqlite"))
    ? 0
    : 1;
NODE
}
# A home shared between machines has one owner lock for all of them. The server
# also locks a file named <boot and PID namespace>@<hostname> (serverOwnerMachine.ts),
# so one held under another machine's name is a server that no PID or loopback
# port here reaches. Prints that hostname. Linux only.
owner_elsewhere() {
  if [ "$RS3_ARCHIVE_MODE" = "1" ]; then
    "$RUNNER_FILE" __ssh-helper owner-elsewhere "$DEFAULT_SERVER_HOME" 2>/dev/null
    return
  fi
  node - "$DEFAULT_SERVER_HOME/userdata/server-owner-machines" 2>/dev/null <<'NODE'
const fs = require("node:fs");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");
const dir = process.argv[2];
const machine = (
  fs.readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim() +
  "-" +
  fs.readlinkSync("/proc/self/ns/pid")
).replace(/[^a-z0-9-]/gi, "");
for (const entry of fs.readdirSync(dir)) {
  const at = entry.indexOf("@");
  if (at <= 0 || !entry.endsWith(".sqlite") || entry.slice(0, at) === machine) continue;
  let db;
  try {
    db = new DatabaseSync(path.join(dir, entry), { readOnly: true });
    db.exec("PRAGMA busy_timeout = 0; SELECT 1 FROM sqlite_schema;");
  } catch (error) {
    if (error?.errcode === 5) {
      process.stdout.write(entry.slice(at + 1, -".sqlite".length));
      break;
    }
  } finally {
    db?.close();
  }
}
NODE
}
resolve_default_runtime_port() {
  if [ "$RS3_ARCHIVE_MODE" = "1" ]; then
    "$RUNNER_FILE" __ssh-helper runtime-port "$DEFAULT_RUNTIME_FILE"
    return
  fi
  node - "$DEFAULT_RUNTIME_FILE" <<'NODE'
const fs = require("node:fs");
const runtimePath = process.argv[2] ?? "";
try {
	  const runtime = JSON.parse(fs.readFileSync(runtimePath, "utf8"));
	  const pid = Number(runtime.pid);
	  const port = Number(runtime.port);
	  if (!Number.isInteger(pid) || pid <= 0 || !Number.isInteger(port)) {
	    process.exit(1);
	  }
  const origin = new URL(String(runtime.origin ?? ""));
  const host =
    origin.hostname === "[::1]"
      ? "::1"
      : ["127.0.0.1", "localhost"].includes(origin.hostname)
        ? "127.0.0.1"
        : "";
  if (origin.protocol !== "http:" || !host) {
    process.exit(1);
  }
  process.kill(pid, 0);
  process.stdout.write(`${pid} ${port} ${host}`);
} catch {
  process.exit(1);
}
NODE
}
REMOTE_PID="$(cat "$PID_FILE" 2>/dev/null || true)"
REMOTE_PORT="$(cat "$PORT_FILE" 2>/dev/null || true)"
REMOTE_MANAGED="$(cat "$MANAGED_FILE" 2>/dev/null || true)"
# The loopback address the server listens on: 127.0.0.1, or ::1 for an adopted server.
REMOTE_HOST="127.0.0.1"
adopt_default_server() {
DEFAULT_RUNTIME_INFO="$(resolve_default_runtime_port 2>/dev/null || true)"
DEFAULT_RUNTIME_PID=""
DEFAULT_REMOTE_PORT=""
DEFAULT_REMOTE_HOST="127.0.0.1"
ADOPTED_PID=""
REMOTE_HOST="127.0.0.1"
if [ -n "$DEFAULT_RUNTIME_INFO" ] && pid_ours "${DEFAULT_RUNTIME_INFO%% *}"; then
  DEFAULT_RUNTIME_PID="${DEFAULT_RUNTIME_INFO%% *}"
  DEFAULT_REMOTE_PORT="${DEFAULT_RUNTIME_INFO#* }"
  case "$DEFAULT_REMOTE_PORT" in
    *" "*)
      DEFAULT_REMOTE_HOST="${DEFAULT_REMOTE_PORT#* }"
      DEFAULT_REMOTE_PORT="${DEFAULT_REMOTE_PORT%% *}"
      ;;
  esac
  REMOTE_HOST="$DEFAULT_REMOTE_HOST"
else
  # Once its server is gone, another OS account can listen on the recorded port.
  DEFAULT_RUNTIME_INFO=""
fi
# The managed server runs on the default home, so it writes the default
# runtime file too. When that file names the PID this launcher recorded as
# managed, it describes our own server and its real port, not one to adopt.
if [ -n "$DEFAULT_REMOTE_PORT" ] && [ "$REMOTE_MANAGED" = "managed" ] && [ "$DEFAULT_RUNTIME_PID" = "$REMOTE_PID" ]; then
  REMOTE_PORT="$DEFAULT_REMOTE_PORT"
  printf '%s\n' "$REMOTE_PORT" >"$PORT_FILE"
  return 0
elif [ -n "$DEFAULT_REMOTE_PORT" ]; then
  REMOTE_PORT="$DEFAULT_REMOTE_PORT"
  if wait_ready "2000"; then
    ADOPTED_PID="$DEFAULT_RUNTIME_PID"
    if [ "$REMOTE_MANAGED" = "managed" ]; then
      if managed_server_running "$REMOTE_PID"; then
        kill "$REMOTE_PID" 2>/dev/null || true
        wait_for_pid_exit "$REMOTE_PID"
      fi
      REMOTE_PID=""
      REMOTE_PORT="$DEFAULT_REMOTE_PORT"
      REMOTE_MANAGED="external"
      rm -f "$PID_FILE"
      printf '%s\n' "$REMOTE_PORT" >"$PORT_FILE"
      printf 'external\n' >"$MANAGED_FILE"
    else
      printf '%s\n' "$REMOTE_PORT" >"$PORT_FILE"
      printf 'external\n' >"$MANAGED_FILE"
      REMOTE_PID=""
      REMOTE_MANAGED="external"
    fi
    return 0
  else
    REMOTE_PID="$(cat "$PID_FILE" 2>/dev/null || true)"
    REMOTE_PORT="$(cat "$PORT_FILE" 2>/dev/null || true)"
    REMOTE_MANAGED="$(cat "$MANAGED_FILE" 2>/dev/null || true)"
    REMOTE_HOST="127.0.0.1"
  fi
fi
return 1
}
# Editing a connection's alias, host, user or port changes its key, so the
# adopted server may be one this desktop started under another key. Ownership
# then moves here, leaving one managed record.
# Another desktop's server stays external.
if adopt_default_server && [ -n "$ADOPTED_PID" ] && [ -n "$LAUNCHER_ID" ]; then
  for SIBLING_DIR in "$DEFAULT_SERVER_HOME"/ssh-launch/*; do
    [ "$SIBLING_DIR" != "$STATE_DIR" ] && [ "$(cat "$SIBLING_DIR/managed" 2>/dev/null || true)" = "managed" ] || continue
    [ "$(cat "$SIBLING_DIR/pid" 2>/dev/null || true)" = "$ADOPTED_PID" ] && managed_server_running "$ADOPTED_PID" || continue
    [ "$(cat "$SIBLING_DIR/launcher" 2>/dev/null || true)" = "$LAUNCHER_ID" ] || break
    REMOTE_PID="$ADOPTED_PID"
    REMOTE_MANAGED="managed"
    printf '%s\n' "$REMOTE_PID" >"$PID_FILE"
    printf 'managed\n' >"$MANAGED_FILE"
    printf 'external\n' >"$SIBLING_DIR/managed"
    rm -f "$SIBLING_DIR/pid"
    printf '%s\n' "$LAUNCHER_ID" >"$STATE_DIR/launcher"
    FOREIGN_LAUNCHER=0
    break
  done
fi
if [ "$REMOTE_MANAGED" = "external" ]; then
  # A server adopted above has just answered. While it is still alive, probing
  # it again could catch a momentary stall and launch a second server beside it.
  if server_running "$ADOPTED_PID"; then
    :
  else
    # Only a live runtime record, adopted above, shows this account's server still owns the
    # recorded port. Once that server is gone, another OS account can listen there.
    REMOTE_PID=""
    REMOTE_PORT=""
    REMOTE_MANAGED=""
  fi
elif [ -n "$REMOTE_PORT" ] && managed_server_running "$REMOTE_PID"; then
  if managed_server_stopping; then
    wait_for_pid_exit "$REMOTE_PID"
    # A server already in its teardown ignores another SIGTERM and has no exit deadline.
    if managed_server_running "$REMOTE_PID"; then
      kill -9 "$REMOTE_PID" 2>/dev/null || true
      wait_for_pid_exit "$REMOTE_PID"
    fi
    if managed_server_running "$REMOTE_PID"; then
      printf 'The previous remote rs3 server (PID %s) is still shutting down. Retry once it has exited.\n' "$REMOTE_PID" >&2
      exit 1
    fi
    REMOTE_PID=""
    REMOTE_PORT=""
    REMOTE_MANAGED=""
  elif [ "$READY_STATUS" -ne 0 ] && ! wait_ready "60000"; then
    printf 'Remote rs3 server is still running but did not become ready. Retry the connection; the server was left running.\n' >&2
    exit 1
  elif [ "$FOREIGN_LAUNCHER" -eq 1 ]; then
    REMOTE_MANAGED="external"
  fi
else
  REMOTE_PID=""
  REMOTE_PORT=""
  REMOTE_MANAGED=""
fi
# The server may answer long before it publishes its runtime record, or never
# publish one; another alias's launch record still names it. Only one server
# owns the home, so the first live one decides.
if [ -z "$REMOTE_PORT" ] && [ -z "$DEFAULT_RUNTIME_INFO" ]; then
  for SIBLING_DIR in "$DEFAULT_SERVER_HOME"/ssh-launch/*; do
    [ "$SIBLING_DIR" != "$STATE_DIR" ] && [ "$(cat "$SIBLING_DIR/managed" 2>/dev/null || true)" = "managed" ] || continue
    managed_server_running "$(cat "$SIBLING_DIR/pid" 2>/dev/null || true)" || continue
    REMOTE_PORT="$(cat "$SIBLING_DIR/port" 2>/dev/null || true)"
    REMOTE_HOST="127.0.0.1"
    if [ -n "$REMOTE_PORT" ] && wait_ready "2000"; then
      REMOTE_MANAGED="external"
      rm -f "$PID_FILE"
      printf '%s\n' "$REMOTE_PORT" >"$PORT_FILE"
      printf 'external\n' >"$MANAGED_FILE"
    else
      REMOTE_PORT=""
    fi
    break
  done
fi
if [ -z "$REMOTE_PORT" ] && [ -f "$DEFAULT_RUNTIME_FILE" ] && ! adopt_default_server; then
  REMOTE_PID=""
  REMOTE_PORT=""
  REMOTE_MANAGED=""
fi
# Wait for the process holding the home to publish its address before starting a server.
OWNER_WAITED=0
OWNER_DEADLINE=$(($(date +%s) + 60))
while [ -z "$REMOTE_PORT" ] && ! managed_server_running "$(cat "$PID_FILE" 2>/dev/null || true)" && home_owned; do
  if adopt_default_server; then break; fi
  REMOTE_PID=""
  REMOTE_PORT=""
  REMOTE_MANAGED=""
  OWNER_HOST="$(owner_elsewhere || true)"
  if [ -n "$OWNER_HOST" ]; then
    printf 'The rs3 server that holds %s runs on %s, which shares this home directory, so no server was started here. To use rs3 on both machines, stop that server and replace %s with a symlink to a directory on a disk the machines do not share. Each machine then has its own rs3 home.\n' "$DEFAULT_SERVER_HOME" "$OWNER_HOST" "$DEFAULT_SERVER_HOME" >&2
    exit 1
  fi
  if [ "$OWNER_WAITED" -ge 60 ] || [ "$(date +%s)" -ge "$OWNER_DEADLINE" ]; then
    printf 'A rs3 server or boot service holds %s but did not become ready, so no second server was started. Retry once it has started.\n' "$DEFAULT_SERVER_HOME" >&2
    exit 1
  fi
  sleep 1
  OWNER_WAITED=$((OWNER_WAITED + 1))
done
if [ -z "$REMOTE_PORT" ]; then
  REMOTE_HOST="127.0.0.1"
  REMOTE_PORT="$(pick_port)" || true
  if [ -z "$REMOTE_PORT" ]; then
    if [ "$RS3_ARCHIVE_MODE" = "1" ]; then
      printf 'Failed to find an available port on the remote host.\n' >&2
    else
      printf 'Failed to find an available port on the remote host. Ensure node is available on PATH.\n' >&2
    fi
    exit 1
  fi
  # Start this launch's log empty. Unlink rather than truncate: a process from an
  # earlier launch can still hold the old log open and keep writing to it.
  rm -f "$LOG_FILE"
  (umask 077 && : >"$LOG_FILE")
  nohup env RS3_NO_BROWSER=1 "$RUNNER_FILE" serve --host 127.0.0.1 --port "$REMOTE_PORT" --base-dir "$DEFAULT_SERVER_HOME" 9>&- >>"$LOG_FILE" 2>&1 < /dev/null &
  REMOTE_PID="$!"
  printf '%s\n' "$REMOTE_PID" >"$PID_FILE"
  printf '%s\n' "$REMOTE_PORT" >"$PORT_FILE"
  printf 'managed\n' >"$MANAGED_FILE"
  # A stop keeps the launcher file; it must name this server's owner.
  if [ -n "$LAUNCHER_ID" ]; then
    printf '%s\n' "$LAUNCHER_ID" >"$STATE_DIR/launcher"
  else
    rm -f "$STATE_DIR/launcher"
  fi
  if ! wait_for_new_server; then
    if server_migrating; then
      printf 'The remote rs3 server is still upgrading its database. It was left running. Retry the connection later.\n' >&2
      exit 1
    fi
    printf 'Remote rs3 server did not become ready on 127.0.0.1:%s.\n' "$REMOTE_PORT" >&2
    if [ -s "$LOG_FILE" ]; then
      tail -n 80 "$LOG_FILE" >&2 2>/dev/null || true
    else
      printf 'It wrote nothing to %s, so it exited before producing any output.\n' "$LOG_FILE" >&2
    fi
    kill "$REMOTE_PID" 2>/dev/null || true
    wait_for_pid_exit "$REMOTE_PID"
    rm -f "$PID_FILE" "$PORT_FILE" "$MANAGED_FILE"
    exit 1
  fi
  # Keep the lock until another alias's launch can find this server, or it
  # would start a second one that loses the home's owner lock.
  RECORD_DEADLINE=$(($(date +%s) + 10))
  while [ "$(date +%s)" -lt "$RECORD_DEADLINE" ]; do
    DEFAULT_RUNTIME_INFO="$(resolve_default_runtime_port 2>/dev/null || true)"
    [ "${DEFAULT_RUNTIME_INFO%% *}" = "$REMOTE_PID" ] && break
    # A host wrapper can spawn the server instead of replacing itself.
    RUNTIME_PID="${DEFAULT_RUNTIME_INFO%% *}"
    RUNTIME_PORT="${DEFAULT_RUNTIME_INFO#* }"
    if [ "${RUNTIME_PORT%% *}" = "$REMOTE_PORT" ] && managed_server_running "$RUNTIME_PID"; then
      RUNTIME_ANCESTOR="$RUNTIME_PID"
      while [ -n "$RUNTIME_ANCESTOR" ] && [ "$RUNTIME_ANCESTOR" != "1" ] && [ "$RUNTIME_ANCESTOR" != "$REMOTE_PID" ]; do
        RUNTIME_ANCESTOR="$(ps -o ppid= -p "$RUNTIME_ANCESTOR" 2>/dev/null | tr -d '[:space:]')"
      done
      if [ "$RUNTIME_ANCESTOR" = "$REMOTE_PID" ]; then
        REMOTE_PID="$RUNTIME_PID"
        printf '%s\n' "$REMOTE_PID" >"$PID_FILE"
        break
      fi
    fi
    sleep 0.1
  done
fi
REMOTE_HOST_FIELD=""
if [ "$REMOTE_HOST" = "::1" ]; then
  REMOTE_HOST_FIELD='"remoteHost":"::1",'
fi
printf '{"remotePort":%s,%s"serverKind":"%s"}\n' "$REMOTE_PORT" "$REMOTE_HOST_FIELD" "${REMOTE_MANAGED:-managed}"
exit 0
}
