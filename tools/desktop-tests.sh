#!/usr/bin/env bash
# Keep the real wallet and power manager off the test bus, including D-Bus activation.
set -euo pipefail
export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo} RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
cargo build --locked -p fileclaw-qml-tests
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export HOME=$work XDG_RUNTIME_DIR=$work/run XDG_CONFIG_HOME=$work/config XDG_DATA_HOME=$work/data XDG_CACHE_HOME=$work/cache
export QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software FILECLAW_SECRET_TESTS=1
unset GNOME_KEYRING_CONTROL DISPLAY WAYLAND_DISPLAY
mkdir -m 700 "$XDG_RUNTIME_DIR"
cat >"$work/bus.conf" <<'XML'
<busconfig>
  <type>session</type><listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow own="*"/><allow send_destination="*"/><allow receive_sender="*"/>
  </policy>
</busconfig>
XML
dbus-run-session --config-file="$work/bus.conf" -- bash -euo pipefail <<'INNER'
python3 -I tests/power_service.py &
power=$!
trap 'kill "$power" 2>/dev/null || true' EXIT
printf 'disposable-test-key' | gnome-keyring-daemon --unlock --components=secrets
for _ in {1..100}; do
    [[ -e $HOME/ready ]] && break
    sleep 0.05
done
test -e "$HOME/ready"
cargo test --locked -p fileclaw-desktop --test secrets --test inhibit -- --ignored --test-threads 1
test -e "$HOME/released"
! compgen -G "$HOME/[0-9]*" >/dev/null || exit 1
"${CARGO_TARGET_DIR:-target}/debug/qml_tests" -input tests/tst_secret_store.qml | tee "$HOME/results"
grep -q '0 failed, 0 skipped' "$HOME/results"
INNER
