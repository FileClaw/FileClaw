#!/usr/bin/env bash
set -euo pipefail

if (( EUID == 0 )); then
    printf 'Run this fixture as a regular desktop user.\n' >&2
    exit 2
fi

port=${1:-40222}
mode=${2:-}
if (( $# > 2 )) || [[ ! $port =~ ^[0-9]{1,5}$ ]] || (( 10#$port < 1024 || 10#$port > 65535 )) ||
    [[ -n $mode && $mode != --without-extensions ]]; then
    printf 'Usage: bash tools/sftp-fixture.sh [port from 1024 to 65535] [--without-extensions]\n' >&2
    exit 2
fi
port=$((10#$port))
sftp_command='internal-sftp'
if [[ $mode == --without-extensions ]]; then
    sftp_command+=' -P fsync,posix-rename'
fi

sshd=$(command -v sshd)
user=$(id -un)
fixture=$(mktemp -d /tmp/filezilla-sftp.XXXXXXXX)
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

mkdir -p "$fixture"/{local,remote,filezilla-home/.config}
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
MaxSessions 2
PermitTTY no
PermitUserRC no
Subsystem sftp internal-sftp
ForceCommand $sftp_command -d $fixture/remote
EOF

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
