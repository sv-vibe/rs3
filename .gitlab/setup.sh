# Writes the config file of every build tool from the addresses in mirrors.yaml and the logins in a
# .netrc. Source it. It runs in images without bash, Node, Python or curl, so it is plain sh.
#
# Reads: NETRC, CA_CERT, DOCKER_AUTH_CONFIG and CI_SERVER_TLS_CA_FILE as GitLab passes them, else
# ~/.netrc.
# Writes to $HOME only: .netrc .npmrc .cargo/ .docker/ .config/rs3-ci/

ci_dir="$HOME/.config/rs3-ci"
ci_mirrors="${CI_MIRRORS_FILE:-.gitlab/mirrors.yaml}"
mkdir -p "$ci_dir" "$HOME/.cargo" "$HOME/.docker"

# Outside a pipeline nothing has read mirrors.yaml yet.
for ci_name in UBUNTU_URL NPM_URL CARGO_INDEX_URL NODE_URL RUST_URL GITHUB_URL WINDOWS_SDK_URL PUBLISH_URL; do
  eval "ci_value=\${$ci_name:-}"
  [ -n "$ci_value" ] || ci_value="$(sed -n "s/^  $ci_name: \"\(.*\)\"\$/\1/p" "$ci_mirrors")"
  export "$ci_name=${ci_value%/}"
done

if [ -s "${NETRC:-}" ] && [ "$NETRC" != "$HOME/.netrc" ]; then
  (umask 077 && cat "$NETRC" >"$HOME/.netrc")
fi

ci_host() { printf '%s' "$1" | sed 's|^[a-z+]*://||; s|/.*||; s|^.*@||'; }

# Prints the login for a host as <user>:<password> in base64, or nothing.
ci_login() {
  [ -s "$HOME/.netrc" ] || return 0
  awk -v host="${1%%:*}" '
    { for (i = 1; i <= NF; i++) word[++count] = $i }
    END {
      for (i = 1; i <= count; i++) {
        if (word[i] == "machine") { mine = (word[++i] == host && !seen); if (mine) seen = 1 }
        else if (word[i] == "default") mine = !seen
        else if (word[i] == "login") { i++; if (mine) user = word[i] }
        else if (word[i] == "password") { i++; if (mine) secret = word[i] }
      }
      if (user != "" && secret != "") printf "%s:%s", user, secret
    }' "$HOME/.netrc" | base64 | tr -d '\n'
}

# Certificates: the image's own, the ones the image build passes in, the company's, and GitLab's.
ci_ca="$ci_dir/ca.pem"
for ci_file in /etc/ssl/certs/ca-certificates.crt "${CA_BUNDLE:-}" "${CA_CERT:-}" "${CI_SERVER_TLS_CA_FILE:-}"; do
  # The empty line keeps two certificates apart when a file does not end with a newline.
  [ ! -s "$ci_file" ] || { cat "$ci_file" && echo; }
done >"$ci_ca"
if [ -s "$ci_ca" ]; then
  export SSL_CERT_FILE="$ci_ca" CURL_CA_BUNDLE="$ci_ca" GIT_SSL_CAINFO="$ci_ca" CARGO_HTTP_CAINFO="$ci_ca" NODE_EXTRA_CA_CERTS="$ci_ca"
fi

# apt, only where it is used: in the image build.
cat >"$ci_dir/apt.conf" <<END
Dir::Etc::sourcelist "$ci_dir/sources.list";
Dir::Etc::sourceparts "-";
Dir::Etc::netrc "$ci_dir/apt.netrc";
Dir::Etc::netrcparts "-";
Acquire::Retries "3";
Acquire::https::CAInfo "$ci_ca";
END
ci_release="$(sed -n 's/^VERSION_CODENAME=//p' /etc/os-release 2>/dev/null || true)"
for ci_pocket in "" -updates -security; do
  printf 'deb %s %s%s main universe\n' "$UBUNTU_URL" "$ci_release" "$ci_pocket"
done >"$ci_dir/sources.list"
# apt sends a login over plain http only if the entry says so.
(
  umask 077
  ci_auth="$(ci_login "$(ci_host "$UBUNTU_URL")" | base64 -d)"
  [ -z "$ci_auth" ] || printf 'machine %s://%s login %s password %s\n' "${UBUNTU_URL%%://*}" "$(ci_host "$UBUNTU_URL")" "${ci_auth%%:*}" "${ci_auth#*:}"
) >"$ci_dir/apt.netrc"

# npm and pnpm.
(
  umask 077
  printf 'registry=%s/\n' "$NPM_URL" >"$HOME/.npmrc"
  ci_auth="$(ci_login "$(ci_host "$NPM_URL")")"
  [ -z "$ci_auth" ] || printf '//%s/:_auth=%s\n' "${NPM_URL#*://}" "$ci_auth" >>"$HOME/.npmrc"
  [ ! -s "$ci_ca" ] || printf 'cafile=%s\n' "$ci_ca" >>"$HOME/.npmrc"
)

# Cargo. The public index is what it uses anyway.
rm -f "$HOME/.cargo/config.toml" "$HOME/.cargo/credentials.toml"
if [ "$(ci_host "$CARGO_INDEX_URL")" != index.crates.io ]; then
  cat >"$HOME/.cargo/config.toml" <<END
[source.crates-io]
replace-with = "mirror"
[registries.mirror]
index = "sparse+$CARGO_INDEX_URL/"
[registry]
global-credential-providers = ["cargo:token"]
END
  ci_auth="$(ci_login "$(ci_host "$CARGO_INDEX_URL")")"
  [ -z "$ci_auth" ] || (umask 077 && printf '[registries.mirror]\ntoken = "Basic %s"\n' "$ci_auth" >"$HOME/.cargo/credentials.toml")
fi

# Docker, for the image build. DOCKER_AUTH_CONFIG may already hold logins for several registries.
(
  umask 077
  {
    printf '{"auths":{'
    [ -z "${DOCKER_AUTH_CONFIG:-}" ] || printf '%s' "$DOCKER_AUTH_CONFIG" | tr -d '\n' | awk '
      { at = index($0, "\"auths\""); if (!at) exit
        text = substr($0, at); text = substr(text, index(text, "{") + 1)
        for (i = 1; i <= length(text); i++) {
          char = substr(text, i, 1)
          if (char == "{") depth++
          if (char == "}" && depth-- == 0) break
        }
        printf "%s", substr(text, 1, i - 1) }' | sed 's/[[:space:]]*$//; s/..*/&,/'
    for ci_image in "${IMAGE_BASE:-}" "${IMAGE_CI:-}"; do
      ci_registry="${ci_image%%/*}"
      case "$ci_registry" in
        "" | "$ci_image" | "${CI_REGISTRY:-}") continue ;;
        *.* | *:* | localhost) ;;
        *) continue ;;
      esac
      ci_auth="$(ci_login "$ci_registry")"
      [ -z "$ci_auth" ] || printf '"%s":{"auth":"%s"},' "$ci_registry" "$ci_auth"
    done
    # The project's own registry; the empty entry only ends the list.
    if [ -n "${CI_REGISTRY:-}" ]; then
      printf '"%s":{"auth":"%s"}' "$CI_REGISTRY" "$(printf '%s:%s' "$CI_REGISTRY_USER" "$CI_REGISTRY_PASSWORD" | base64 | tr -d '\n')"
    else
      printf '"localhost":{}'
    fi
    printf '}}\n'
  } >"$HOME/.docker/config.json"
)

# ci_fetch <name in mirrors.yaml> <path below it> <SHA-256> <file>
ci_fetch() {
  eval "ci_url=\$$1$2"
  # A connection that sends nothing for two minutes counts as broken, and is tried again.
  curl --netrc-optional --fail --silent --show-error --location --connect-timeout 30 --speed-limit 1 --speed-time 120 --retry 5 --retry-all-errors --create-dirs --output "$4" "$ci_url" &&
    printf '%s  %s\n' "$3" "$4" | sha256sum -c - >/dev/null && return 0
  echo "Could not get $ci_url. Check $1 in .gitlab/mirrors.yaml." >&2
  return 1
}

# Names every address that does not answer, instead of stopping at the first.
ci_check_mirrors() {
  ci_failed=0
  while read -r ci_name ci_path; do
    eval "ci_url=\${$ci_name}"
    [ -n "$ci_url" ] || continue
    # curl also prints the errors of attempts it repeated, so only its result counts.
    ci_answer="$(curl --netrc-optional --silent --show-error --location --retry 3 --retry-all-errors --max-time 60 --range 0-0 --output /dev/null --write-out '%{http_code}' "$ci_url$ci_path" 2>"$ci_dir/check.log")" &&
      case "$ci_answer" in
        2??) echo "ok      $ci_name  $ci_url"; continue ;;
      esac
    echo "FAILED  $ci_name  $ci_url$ci_path  ($(tail -n 1 "$ci_dir/check.log") $ci_answer)"
    ci_failed=1
  done <<END
UBUNTU_URL /dists/jammy/Release
NPM_URL /pnpm
CARGO_INDEX_URL /config.json
NODE_URL /v26.15.1/SHASUMS256.txt
RUST_URL /channel-rust-1.100.1.toml.sha256
GITHUB_URL /electron/electron/releases/download/v44.13.3/SHASUMS256.txt
WINDOWS_SDK_URL
END
  [ "$ci_failed" = 0 ] || echo "Fix the addresses above in .gitlab/mirrors.yaml or in GitLab's CI/CD variables." >&2
  return "$ci_failed"
}
