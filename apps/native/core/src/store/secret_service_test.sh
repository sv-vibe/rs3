#!/bin/bash
# Runs the keyring test on a private D-Bus session, so the user's keyring is never contacted and no
# prompt can appear. Needs dbus-daemon, gnome-keyring-daemon and python-dbus.
# usage: secret_service_test.sh <test binary built by cargo test --no-run>
set -eu
folder=$(mktemp -d)
mkdir -m 700 "$folder"/{control,data,home,runtime}
cat > "$folder/bus.conf" <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path=$folder/bus</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
EOF
dbus-daemon --config-file="$folder/bus.conf" --nofork --nopidfile & bus=$!
trap 'kill $bus; wait $bus || true; rm -rf "$folder"' EXIT
until [ -S "$folder/bus" ]; do sleep 0.05; done
env -i "PATH=$PATH" "HOME=$folder/home" "XDG_DATA_HOME=$folder/data" "XDG_RUNTIME_DIR=$folder/runtime" \
  "DBUS_SESSION_BUS_ADDRESS=unix:path=$folder/bus" "RS3_TEST_SECRET_SERVICE=$folder" RUST_BACKTRACE=1 \
  "$1" --exact store::tests::secret_service::a_real_keyring_that_locks_dies_and_hangs --nocapture
