#!/bin/sh
# Builds the CI image unless the registry has it, and writes its name to image.env for later jobs.
# Its tag changes with the recipe and with every address that goes into it.
set -eu
. .gitlab/setup.sh
tag="$({ cat apps/native/packaging/Dockerfile .gitlab/setup.sh; echo "$IMAGE_BASE $UBUNTU_URL $NPM_URL $CARGO_INDEX_URL $NODE_URL $RUST_URL $GITHUB_URL $WINDOWS_SDK_URL"; } | sha256sum | cut -c1-16)"
image="$IMAGE_CI:$tag"
echo "CI_IMAGE=$image" >image.env

build() { buildctl-daemonless.sh build --frontend dockerfile.v0 "$@"; }
probe="$(mktemp -d)"
echo "FROM $image" >"$probe/Dockerfile"
if build --local context="$probe" --local dockerfile="$probe" >"$probe/log" 2>&1; then
  echo "$image is up to date."
  exit 0
fi
echo "Building $image, because the registry did not give it:"
grep -i error "$probe/log" | tail -n 2 || true
touch "$HOME/.netrc"
build --local context=. --local dockerfile=apps/native/packaging \
  --opt build-arg:IMAGE_BASE="$IMAGE_BASE" \
  --opt build-arg:UBUNTU_URL="$UBUNTU_URL" \
  --opt build-arg:NPM_URL="$NPM_URL" \
  --opt build-arg:CARGO_INDEX_URL="$CARGO_INDEX_URL" \
  --opt build-arg:NODE_URL="$NODE_URL" \
  --opt build-arg:RUST_URL="$RUST_URL" \
  --opt build-arg:GITHUB_URL="$GITHUB_URL" \
  --opt build-arg:WINDOWS_SDK_URL="$WINDOWS_SDK_URL" \
  --secret id=netrc,src="$HOME/.netrc" --secret id=ca,src="$SSL_CERT_FILE" \
  --output type=image,name="$image",push=true
