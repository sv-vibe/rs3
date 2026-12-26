#!/bin/sh
# usage: publish.sh <version> <file>...
# Uploads a release to $PUBLISH_URL/v<version>/. SHA256SUMS goes last and marks it as complete, so
# a failed upload can be repeated, while a complete release is never replaced.
set -eu
. .gitlab/setup.sh
version=$1
shift
if [ -z "$PUBLISH_URL" ]; then
  echo "PUBLISH_URL is empty, so nothing is published. Set it in .gitlab/mirrors.yaml or in GitLab's CI/CD variables."
  exit 0
fi
release="$PUBLISH_URL/v$version"
status="$(curl --netrc-optional --silent --show-error --location --head --output /dev/null --write-out '%{http_code}' "$release/SHA256SUMS")" || true
case "$status" in
  404) ;;
  2??) echo "$release is published already. Releases are never replaced; use a new version." >&2; exit 1 ;;
  *) echo "$release answered with status $status. Check PUBLISH_URL, and the login for its host in NETRC." >&2; exit 1 ;;
esac
sums="$(mktemp)"
for file; do
  (cd "$(dirname "$file")" && sha256sum "$(basename "$file")") >>"$sums"
done
upload() {
  curl --netrc-optional --fail --silent --show-error --output /dev/null --upload-file "$1" "$release/$2" && return
  echo "Could not upload $release/$2. The login in NETRC needs the right to write and overwrite there. Run this job again to repeat the release." >&2
  exit 1
}
for file; do
  upload "$file" "$(basename "$file")"
  echo "Uploaded $release/$(basename "$file")"
done
upload "$sums" SHA256SUMS
echo "Published $release"
