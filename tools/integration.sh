#!/usr/bin/env bash
set -euo pipefail
export QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software LC_ALL=C.UTF-8
unset SSH_AUTH_SOCK FILECLAW_SECRET_TESTS
cargo build --locked --workspace --bins
work=$(mktemp -d)
export XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data"
SFTP_FIXTURE_USER=$(id -un)
export SFTP_FIXTURE_USER
pid=
stop_fixture() {
    if [[ -n $pid ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" || true
    fi
    pid=
}
trap 'stop_fixture; rm -rf -- "$work"' EXIT
# Start the server from tools/sftp-fixture.sh, in the mode given if any.
start_fixture() {
    SFTP_FIXTURE_PORT=$(python3 -Ic 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
    bash tools/sftp-fixture.sh "$SFTP_FIXTURE_PORT" "$@" >"$work/server" 2>&1 &
    pid=$!
    for _ in {1..100}; do
        if grep -q 'Press Ctrl' "$work/server" && (exec 3<>"/dev/tcp/127.0.0.1/$SFTP_FIXTURE_PORT") 2>/dev/null; then break; fi
        sleep 0.1
    done
    SFTP_FIXTURE_DIR=$(sed -n 's/^Fixture directory: //p' "$work/server")
    export SFTP_FIXTURE_DIR SFTP_FIXTURE_PORT
    [[ -d $SFTP_FIXTURE_DIR ]] || { cat "$work/server"; exit 1; }
}
qml_tests() {
    "$bin/qml_tests" -input "tests/$1.qml" | tee "$work/results"
    grep -q '0 failed, 0 skipped' "$work/results"
}
start_fixture
bin=${CARGO_TARGET_DIR:-target}/debug
"$bin/sftp-check"
cargo test --locked -p fileclaw-sftp --test links_e2e --test resume_e2e --test search_e2e --test transfer_options_e2e -- --ignored --test-threads 1
cargo test --locked -p fileclaw-sftp --test password_login signs_via_isolated_ssh_agent -- --ignored
qml_tests tst_sftp_fixture
qml_tests tst_main_window
# Remote search again, on a server that runs commands.
stop_fixture
start_fixture --with-shell
export SFTP_FIXTURE_SHELL=1
cargo test --locked -p fileclaw-sftp --test search_e2e -- --ignored --test-threads 1
qml_tests tst_main_window
bash tools/upload-compat.sh
bash tools/proxy-check.sh
