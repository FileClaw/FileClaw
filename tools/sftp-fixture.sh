#!/usr/bin/env bash
set -euo pipefail

if (( EUID == 0 )); then
    printf 'Run this fixture as a regular desktop user.\n' >&2
    exit 2
fi

port=${1:-40222}
mode=${2:-}
if (( $# > 2 )) || [[ ! $port =~ ^[0-9]{1,5}$ ]] || (( 10#$port < 1024 || 10#$port > 65535 )) ||
    [[ -n $mode && $mode != --without-extensions && $mode != --without-readback && $mode != --without-copy-data && $mode != --with-shell ]]; then
    printf 'Usage: bash tools/sftp-fixture.sh [port from 1024 to 65535] [--without-extensions|--without-readback|--without-copy-data|--with-shell]\n' >&2
    exit 2
fi
port=$((10#$port))
fixture_sessions=2
if [[ ${SFTP_BENCH_CHANNELS:-} == 1 ]]; then fixture_sessions=4; fi
sftp_command='internal-sftp'
if [[ $mode == --without-extensions ]]; then
    sftp_command+=' -P fsync,posix-rename'
elif [[ $mode == --without-readback ]]; then
    sftp_command+=' -P read'
elif [[ $mode == --without-copy-data ]]; then
    sftp_command+=' -P copy-data'
fi

sshd=$(command -v sshd)
user=$(id -un)
fixture=$(mktemp -d /tmp/fileclaw-sftp.XXXXXXXX)
server_pid=

cleanup() {
    if [[ -n $server_pid ]]; then
        kill "$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
    fi
    rm -rf -- "$fixture"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir -p "$fixture"/{local,remote}
printf 'Upload fixture\n' > "$fixture/local/upload.txt"
printf 'Download fixture\n' > "$fixture/remote/download.txt"
ssh-keygen -q -t ed25519 -N '' -f "$fixture/host_key"
ssh-keygen -q -t ed25519 -N '' -f "$fixture/client_key"
printf '[127.0.0.1]:%s %s\n' "$port" "$(cat "$fixture/host_key.pub")" > "$fixture/known_hosts"

# The generated keys live in a private directory under the shared /tmp parent.
cat > "$fixture/sshd_config" <<EOF
AddressFamily inet
ListenAddress 127.0.0.1
Port $port
HostKey $fixture/host_key
PidFile $fixture/sshd.pid
AuthorizedKeysFile $fixture/client_key.pub
StrictModes no
AllowUsers $user
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
DisableForwarding yes
MaxSessions ${fixture_sessions}
PermitTTY no
PermitUserRC no
EOF
if [[ $mode == --with-shell ]]; then
    printf 'Subsystem sftp internal-sftp -d %s\n' "$fixture/remote"
else
    printf 'Subsystem sftp internal-sftp\nForceCommand %s -d %s\n' "$sftp_command" "$fixture/remote"
fi >> "$fixture/sshd_config"

"$sshd" -t -f "$fixture/sshd_config"
"$sshd" -D -e -f "$fixture/sshd_config" &
server_pid=$!

printf 'Fixture directory: %s\n' "$fixture"
printf 'Endpoint: sftp://%s@127.0.0.1:%s\n' "$user" "$port"
printf 'Client key: %s/client_key\n' "$fixture"
printf 'Server host key: '
ssh-keygen -lf "$fixture/host_key.pub"
printf 'Press Ctrl+C to stop the server and remove the fixture.\n'
wait "$server_pid"
