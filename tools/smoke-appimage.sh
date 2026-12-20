#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 ]]
image=$(realpath "$1")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
"$image" --appimage-extract >/dev/null
env -i HOME="$work" PATH=/usr/bin:/bin LANG=C.UTF-8 QT_QPA_PLATFORM=offscreen \
    QT_QUICK_BACKEND=software FILECLAW_SNAPSHOT="$work/window.png" \
    timeout 30 ./squashfs-root/AppRun
test -s window.png
[[ $(file --brief --mime-type window.png) == image/png ]]
