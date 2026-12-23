#!/usr/bin/env bash
set -euo pipefail
export QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software LC_ALL=C.UTF-8
unset SSH_AUTH_SOCK FILECLAW_SECRET_TESTS
cargo build --locked --workspace --bins
work=$(mktemp -d)
export XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data"
SFTP_FIXTURE_USER=$(id -un)
SFTP_FIXTURE_PORT=$(python3 -Ic 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
export SFTP_FIXTURE_USER SFTP_FIXTURE_PORT
bash tools/sftp-fixture.sh "$SFTP_FIXTURE_PORT" >"$work/server" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true; rm -rf -- "$work"' EXIT
for _ in {1..100}; do
    if grep -q 'Press Ctrl' "$work/server" && (exec 3<>"/dev/tcp/127.0.0.1/$SFTP_FIXTURE_PORT") 2>/dev/null; then break; fi
    sleep 0.1
done
SFTP_FIXTURE_DIR=$(sed -n 's/^Fixture directory: //p' "$work/server")
export SFTP_FIXTURE_DIR
[[ -d $SFTP_FIXTURE_DIR ]] || { cat "$work/server"; exit 1; }
bin=${CARGO_TARGET_DIR:-target}/debug
"$bin/sftp-check"
cargo test --locked -p fileclaw-sftp --test links_e2e --test resume_e2e --test transfer_options_e2e -- --ignored --test-threads 1
cargo test --locked -p fileclaw-sftp --test password_login signs_via_isolated_ssh_agent -- --ignored
for tests in tst_sftp_fixture tst_main_window; do
    "$bin/qml_tests" -input "tests/$tests.qml" | tee "$work/results"
    grep -q '0 failed, 0 skipped' "$work/results"
done
bash tools/upload-compat.sh
bash tools/proxy-check.sh
