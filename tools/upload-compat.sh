#!/usr/bin/env bash
# Exercise the same upload against OpenSSH with restricted SFTP operations.
set -euo pipefail
unset SSH_AUTH_SOCK
export SFTP_FIXTURE_USER
SFTP_FIXTURE_USER=$(id -un)

check_upload_mode() (
    export SFTP_TEST_MODE=$1 SFTP_FIXTURE_PORT SFTP_FIXTURE_DIR
    SFTP_FIXTURE_PORT=$(python3 -Ic 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
    log=$(mktemp)
    bash tools/sftp-fixture.sh "$SFTP_FIXTURE_PORT" "$1" >"$log" 2>&1 &
    pid=$!
    trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true; rm -f -- "$log"' EXIT
    for _ in {1..100}; do
        if grep -q 'Press Ctrl' "$log" && (exec 3<>"/dev/tcp/127.0.0.1/$SFTP_FIXTURE_PORT") 2>/dev/null; then break; fi
        sleep 0.1
    done
    SFTP_FIXTURE_DIR=$(sed -n 's/^Fixture directory: //p' "$log")
    [[ -d $SFTP_FIXTURE_DIR ]] || { cat "$log"; exit 1; }
    cargo test --locked -p fileclaw-sftp --test resume_e2e "${2:-parallel_upload_compatibility_and_safe_overwrite}" -- --ignored
)
check_upload_mode --without-extensions
check_upload_mode --without-readback
check_upload_mode --without-copy-data parallel_upload_recovers_high_range_into_a_new_remote_file
