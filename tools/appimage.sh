#!/usr/bin/env bash
# Builds FileClaw as an AppImage, written to build/appimage/.
#
#   tools/appimage.sh          builds in an Ubuntu 26.04 container (Docker or Podman)
#   tools/appimage.sh deps     installs the build packages (Ubuntu 26.04, as root)
#   tools/appimage.sh package  builds and packages on this system
#
# The app needs Qt 6.9 or newer. Ubuntu 26.04 is the oldest supported
# distribution with that and KDE Frameworks 6, and an AppImage runs only where
# glibc is at least as new as where it was built: here 2.43.
set -euo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
out=$repo/build/appimage
image=docker.io/library/ubuntu:26.04

# linuxdeploy and its Qt plugin, pinned to a release and checked.
linuxdeploy_url=https://github.com/linuxdeploy/linuxdeploy/releases/download/1-alpha-20251107-1/linuxdeploy-x86_64.AppImage
linuxdeploy_sha256=c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d
qt_plugin_url=https://github.com/linuxdeploy/linuxdeploy-plugin-qt/releases/download/1-alpha-20250213-1/linuxdeploy-plugin-qt-x86_64.AppImage
qt_plugin_sha256=15106be885c1c48a021198e7e1e9a48ce9d02a86dd0a1848f00bdbf3c1c92724

install_deps() {
    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    apt-get install -y --no-install-recommends \
        build-essential ca-certificates curl file git pkgconf rustup \
        qmake6 qt6-base-dev qt6-declarative-dev qt6-declarative-dev-tools \
        libkf6coreaddons-dev libkf6kio-dev libkf6service-dev \
        qt6-wayland qt6-svg-plugins qt6-image-formats-plugins \
        qml6-module-qtcore qml6-module-qtqml-models qml6-module-qtqml-workerscript \
        qml6-module-qtquick qml6-module-qtquick-controls qml6-module-qtquick-dialogs \
        qml6-module-qtquick-layouts qml6-module-qtquick-templates \
        qml6-module-qtquick-window qml6-module-qt-labs-folderlistmodel \
        qml6-module-org-kde-kirigami qml6-module-org-kde-desktop \
        plasma-integration kde-style-breeze
    rustup toolchain install stable --profile minimal
    rustup default stable
}

# Downloads `url` to `file` unless it is there, and checks it.
fetch() {
    local url=$1 sha256=$2 file=$3
    [[ -f $file ]] || curl -fsSL --retry 3 -o "$file" "$url"
    echo "$sha256  $file" | sha256sum -c --quiet -
    chmod +x "$file"
}

# Copies a folder from Qt's install into the same place under the AppDir.
copy_from_qt() {
    local from=$1 to=$2
    mkdir -p "$(dirname "$to")"
    cp -a "$from" "$to"
}

package() {
    cd "$repo"
    export QMAKE=${QMAKE:-/usr/bin/qmake6}
    export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$out/target}
    local version qt_qml qt_plugins appdir tools
    version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
    qt_qml=$("$QMAKE" -query QT_INSTALL_QML)
    qt_plugins=$("$QMAKE" -query QT_INSTALL_PLUGINS)

    cargo build --locked --release --bin fileclaw

    appdir=$out/AppDir
    tools=$out/tools
    rm -rf "$appdir"
    mkdir -p "$tools"
    fetch "$linuxdeploy_url" "$linuxdeploy_sha256" "$tools/linuxdeploy-x86_64.AppImage"
    fetch "$qt_plugin_url" "$qt_plugin_sha256" "$tools/linuxdeploy-plugin-qt-x86_64.AppImage"

    install -Dm755 "$CARGO_TARGET_DIR/release/fileclaw" "$appdir/usr/bin/fileclaw"
    install -Dm644 data/fileclaw.desktop "$appdir/usr/share/applications/fileclaw.desktop"
    install -Dm644 data/icons/fileclaw.svg "$appdir/usr/share/icons/hicolor/scalable/apps/fileclaw.svg"

    # What Qt loads by name at run time, so no import scanner finds it: the
    # KDE desktop style for Qt Quick Controls and Kirigami, the Breeze style
    # it draws with, and Plasma's platform theme with its file dialog. linuxdeploy then adds the
    # libraries they need.
    copy_from_qt "$qt_qml/org/kde/desktop" "$appdir/usr/qml/org/kde/desktop"
    copy_from_qt "$qt_qml/org/kde/qqc2desktopstyle" "$appdir/usr/qml/org/kde/qqc2desktopstyle"
    copy_from_qt "$qt_plugins/kf6/kirigami" "$appdir/usr/plugins/kf6/kirigami"
    copy_from_qt "$qt_plugins/platformthemes/KDEPlasmaPlatformTheme6.so" \
        "$appdir/usr/plugins/platformthemes/KDEPlasmaPlatformTheme6.so"
    copy_from_qt "$qt_plugins/styles/breeze6.so" "$appdir/usr/plugins/styles/breeze6.so"
    # The Wayland platform's own plugins, which linuxdeploy-plugin-qt does
    # not know to add for Qt 6.10's single Wayland plugin.
    local dir
    for dir in "$qt_plugins"/wayland-*; do
        # Compositor plugins: of no use to a client.
        [[ $dir == *-server ]] && continue
        copy_from_qt "$dir" "$appdir/usr/plugins/$(basename "$dir")"
    done

    export APPIMAGE_EXTRACT_AND_RUN=1
    export QML_SOURCES_PATHS=$repo/qml
    export EXTRA_QT_MODULES="svg;waylandclient"
    # Qt 6.10 put the Wayland platforms in one plugin; older Qt has several.
    # Offscreen is for checks without a display.
    local platform platforms=()
    for platform in libqwayland.so libqwayland-egl.so libqwayland-generic.so libqoffscreen.so; do
        [[ -f $qt_plugins/platforms/$platform ]] && platforms+=("$platform")
    done
    EXTRA_PLATFORM_PLUGINS=$(IFS=';' && echo "${platforms[*]}")
    export EXTRA_PLATFORM_PLUGINS
    export LINUXDEPLOY_OUTPUT_VERSION=$version
    export OUTPUT=$out/FileClaw-$version-x86_64.AppImage
    export PATH=$tools:$PATH
    rm -f "$OUTPUT"
    "$tools/linuxdeploy-x86_64.AppImage" --appdir "$appdir" \
        --deploy-deps-only "$appdir/usr/qml/org/kde" \
        --deploy-deps-only "$appdir/usr/plugins/kf6" \
        --deploy-deps-only "$appdir/usr/plugins/platformthemes" \
        --deploy-deps-only "$appdir/usr/plugins/styles" \
        --deploy-deps-only "$appdir/usr/plugins/wayland-decoration-client" \
        --deploy-deps-only "$appdir/usr/plugins/wayland-graphics-integration-client" \
        --deploy-deps-only "$appdir/usr/plugins/wayland-shell-integration" \
        --desktop-file "$appdir/usr/share/applications/fileclaw.desktop" \
        --icon-file "$appdir/usr/share/icons/hicolor/scalable/apps/fileclaw.svg" \
        --plugin qt --output appimage
    echo "Built $OUTPUT"
}

in_container() {
    local engine
    if command -v podman >/dev/null; then
        engine=podman
    elif command -v docker >/dev/null; then
        engine=docker
    else
        echo "Docker or Podman is needed to build in a container." >&2
        exit 1
    fi
    mkdir -p "$out"
    # Root in the container makes root-owned files here, so hand them back.
    "$engine" run --rm -v "$repo:/src" -w /src "$image" bash -c \
        "trap 'chown -R $(id -u):$(id -g) /src/build/appimage' EXIT
         tools/appimage.sh deps && tools/appimage.sh package"
}

case ${1:-container} in
    deps) install_deps ;;
    package) package ;;
    container) in_container ;;
    *)
        echo "usage: $0 [deps|package|container]" >&2
        exit 2
        ;;
esac
