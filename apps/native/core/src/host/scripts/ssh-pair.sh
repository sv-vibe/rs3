set -eu
STATE_DIR="$HOME/.rs3/ssh-launch/0000rs3statekey0"
DEFAULT_SERVER_HOME="$HOME/.rs3"
RUNNER_FILE="$STATE_DIR/run-rs3.sh"
if [ -L "$HOME/.rs3" ] && [ ! -e "$HOME/.rs3" ]; then
  (cd "$HOME" && mkdir -p "$(readlink .rs3)")
fi
mkdir -p "$STATE_DIR"
cat >"$RUNNER_FILE" <<'SH'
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
chmod 700 "$RUNNER_FILE"
PAIRING_BASE_DIR="$DEFAULT_SERVER_HOME"
"$RUNNER_FILE" auth pairing create --base-dir "$PAIRING_BASE_DIR" --json
