#!/usr/bin/env bash
# Connects the SFTP client to a real OpenSSH server through each supported proxy type:
# OpenSSH's own SOCKS 4 and SOCKS 5 proxy (ssh -D), tools/test-proxy.py for HTTP CONNECT
# and SOCKS 5 with a login, and an OpenSSH jump server for the SSH proxy. Run from the repository root: bash tools/proxy-check.sh
set -euo pipefail

if (( EUID == 0 )); then
    printf 'Run this check as a regular desktop user.\n' >&2
    exit 2
fi
root=$(cd "$(dirname "$0")/.." && pwd)
user=$(id -un)
work=$(mktemp -d /tmp/filezilla-proxy.XXXXXXXX)
pids=()
# shellcheck disable=SC2329 # Runs from the EXIT trap below.
cleanup() {
    for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
    wait 2>/dev/null || true
    rm -rf -- "$work"
}
trap cleanup EXIT

free_port() {
    python3 -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'
}
wait_port() {
    for _ in $(seq 50); do
        (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null && return 0
        sleep 0.1
    done
    printf 'Nothing is listening on port %s\n' "$1" >&2
    return 1
}

mkdir -p "$work/remote"
printf 'Download fixture\n' > "$work/remote/download.txt"
ssh-keygen -q -t ed25519 -N '' -f "$work/host_key"
ssh-keygen -q -t ed25519 -N '' -f "$work/jump_host_key"
ssh-keygen -q -t ed25519 -N '' -f "$work/client_key"
sftp_port=$(free_port)
jump_port=$(free_port)

# The SFTP server, as in tools/sftp-fixture.sh.
cat > "$work/sftpd_config" <<CONFIG
ListenAddress 127.0.0.1
Port $sftp_port
HostKey $work/host_key
PidFile $work/sftpd.pid
AuthorizedKeysFile $work/client_key.pub
StrictModes no
AllowUsers $user
AuthenticationMethods publickey
DisableForwarding yes
PermitTTY no
Subsystem sftp internal-sftp
ForceCommand internal-sftp -d $work/remote
CONFIG
# A second server that only forwards: ssh -D uses it as the SOCKS proxy, and the client uses
# it directly as the SSH proxy (jump host). Password logins are offered so that a wrong proxy
# password is rejected by the server itself; an unprivileged sshd cannot accept any password.
cat > "$work/jumpd_config" <<CONFIG
ListenAddress 127.0.0.1
Port $jump_port
HostKey $work/jump_host_key
PidFile $work/jumpd.pid
AuthorizedKeysFile $work/client_key.pub
StrictModes no
AllowUsers $user
AuthenticationMethods publickey password
PubkeyAuthentication yes
PasswordAuthentication yes
KbdInteractiveAuthentication no
UsePAM no
AllowTcpForwarding local
PermitTTY no
ForceCommand /bin/false
CONFIG
sshd=$(command -v sshd)
"$sshd" -D -e -f "$work/sftpd_config" 2>"$work/sftpd.log" & pids+=($!)
"$sshd" -D -e -f "$work/jumpd_config" 2>"$work/jumpd.log" & pids+=($!)
wait_port "$sftp_port"
wait_port "$jump_port"

socks_port=$(free_port)
ssh -N -D "127.0.0.1:$socks_port" -p "$jump_port" -i "$work/client_key" \
    -o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=no -o LogLevel=ERROR \
    -o ExitOnForwardFailure=yes "$user@127.0.0.1" & pids+=($!)
http_port=$(free_port)
python3 -I "$root/tools/test-proxy.py" http "$http_port" proxy-user 'pröxy pass' & pids+=($!)
login_port=$(free_port)
python3 -I "$root/tools/test-proxy.py" socks5 "$login_port" proxy-user 'pröxy pass' & pids+=($!)
wait_port "$socks_port"
wait_port "$http_port"
wait_port "$login_port"

export SFTP_FIXTURE_DIR=$work SFTP_FIXTURE_USER=$user SFTP_FIXTURE_PORT=$sftp_port
cargo build -q --manifest-path "$root/Cargo.toml" -p fileclaw-sftp --tests
run() {
    local label=$1
    shift
    if env "$@" cargo test -q --manifest-path "$root/Cargo.toml" -p fileclaw-sftp \
            --test proxy_e2e -- --ignored --test-threads 1 >"$work/test.log" 2>&1; then
        printf 'PASS: %s\n' "$label"
    else
        printf 'FAIL: %s\n' "$label"
        cat "$work/test.log"
        failed=1
    fi
}
failed=0
run "SOCKS 5 through OpenSSH" PROXY_KIND=socks5 PROXY_PORT="$socks_port"
run "SOCKS 5 through OpenSSH, server by name" PROXY_KIND=socks5 PROXY_PORT="$socks_port" PROXY_BY_NAME=1
run "SOCKS 4 through OpenSSH" PROXY_KIND=socks4 PROXY_PORT="$socks_port"
run "SOCKS 4a through OpenSSH, server by name" PROXY_KIND=socks4 PROXY_PORT="$socks_port" PROXY_BY_NAME=1
run "HTTP CONNECT with login" PROXY_KIND=http PROXY_PORT="$http_port" PROXY_USER=proxy-user \
    'PROXY_PASSWORD=pröxy pass' PROXY_REJECT_PORT="$http_port"
run "SOCKS 5 with login" PROXY_KIND=socks5 PROXY_PORT="$login_port" PROXY_USER=proxy-user \
    'PROXY_PASSWORD=pröxy pass' PROXY_REJECT_PORT="$login_port" PROXY_BY_NAME=1
run "SSH proxy (jump host) with key login, wrong password and rejected host key" \
    PROXY_KIND=ssh PROXY_PORT="$jump_port" PROXY_USER="$user"
run "SSH proxy (jump host), server by name" PROXY_KIND=ssh PROXY_PORT="$jump_port" PROXY_USER="$user" \
    PROXY_BY_NAME=1
# A proxy that is not running must fail the connection, never fall back to a direct one.
if env PROXY_KIND=socks5 PROXY_PORT="$(free_port)" cargo test -q --manifest-path "$root/Cargo.toml" \
        -p fileclaw-sftp --test proxy_e2e -- --ignored --exact lists_the_server_through_the_proxy \
        >"$work/test.log" 2>&1; then
    printf 'FAIL: connected although the proxy is not running\n'
    failed=1
elif grep -q 'Could not reach the proxy' "$work/test.log"; then
    printf 'PASS: no direct connection when the proxy is down\n'
else
    printf 'FAIL: unexpected error with the proxy down\n'
    cat "$work/test.log"
    failed=1
fi
exit "$failed"
