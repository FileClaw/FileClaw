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
image=docker.io/library/ubuntu:26.04@sha256:59ece4bf6b7ecc5850550e13c2703fd252715fa4b0108bddb402651f68274c4c
rust_version=1.100.1
snapshot=20261215T000000Z
export SOURCE_DATE_EPOCH=1797292800

# linuxdeploy and its Qt plugin, pinned to a release and checked.
linuxdeploy_url=https://github.com/linuxdeploy/linuxdeploy/releases/download/1-alpha-20251107-1/linuxdeploy-x86_64.AppImage
linuxdeploy_sha256=c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d
qt_plugin_url=https://github.com/linuxdeploy/linuxdeploy-plugin-qt/releases/download/1-alpha-20250213-1/linuxdeploy-plugin-qt-x86_64.AppImage
qt_plugin_sha256=15106be885c1c48a021198e7e1e9a48ce9d02a86dd0a1848f00bdbf3c1c92724

install_deps() {
    export DEBIAN_FRONTEND=noninteractive
    # Bootstrap TLS from the signed base release. Restrict all subsequent
    # package resolution to the same dated Ubuntu archive, including security.
    local sources
    sources=$(mktemp --suffix=.list)
    chmod 644 "$sources"
    local apt=(apt-get -o "Dir::Etc::sourcelist=$sources" -o Dir::Etc::sourceparts=- -o APT::Update::Error-Mode=any)
    echo "deb http://archive.ubuntu.com/ubuntu resolute main" >"$sources"
    "${apt[@]}" update
    "${apt[@]}" install -y --no-install-recommends ca-certificates
    local suite
    : >"$sources"
    for suite in resolute resolute-updates resolute-security; do
        echo "deb https://snapshot.ubuntu.com/ubuntu/$snapshot/ $suite main restricted universe multiverse" >>"$sources"
    done
    "${apt[@]}" update
    "${apt[@]}" install -y --no-install-recommends \
        build-essential ca-certificates curl file git pkgconf rustup \
        qmake6 qt6-base-dev qt6-declarative-dev qt6-declarative-dev-tools \
        libkf6coreaddons-dev libkf6dbusaddons-dev libkf6kio-dev libkf6service-dev libkf6windowsystem-dev \
        qt6-wayland qt6-svg-plugins qt6-image-formats-plugins \
        qml6-module-qtcore qml6-module-qtqml-models qml6-module-qtqml-workerscript \
        qml6-module-qtquick qml6-module-qtquick-controls qml6-module-qtquick-dialogs \
        qml6-module-qtquick-layouts qml6-module-qtquick-templates \
        qml6-module-qtquick-window qml6-module-qt-labs-folderlistmodel \
        qml6-module-org-kde-kirigami qml6-module-org-kde-desktop \
        plasma-integration kde-style-breeze
    rm -f "$sources"
    rustup toolchain install "$rust_version" --profile minimal
    rustup default "$rust_version"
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

    mkdir -p "$out"
    {
        echo "$image"
        echo "Ubuntu snapshot $snapshot"
        echo "SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH"
        sha256sum Cargo.lock
        rustc -Vv
        dpkg-query -W
    } >"$out/build-info.txt"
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
    # it draws with, Plasma's platform theme with its file dialog, and the KIO
    # plugin that lists folders in that dialog. linuxdeploy then adds the
    # libraries they need.
    copy_from_qt "$qt_qml/org/kde/desktop" "$appdir/usr/qml/org/kde/desktop"
    copy_from_qt "$qt_qml/org/kde/qqc2desktopstyle" "$appdir/usr/qml/org/kde/qqc2desktopstyle"
    copy_from_qt "$qt_plugins/kf6/kwindowsystem" "$appdir/usr/plugins/kf6/kwindowsystem"
    copy_from_qt "$qt_plugins/kf6/kirigami" "$appdir/usr/plugins/kf6/kirigami"
    copy_from_qt "$qt_plugins/kf6/kio/kio_file.so" "$appdir/usr/plugins/kf6/kio/kio_file.so"
    copy_from_qt "$qt_plugins/platformthemes/KDEPlasmaPlatformTheme6.so" \
        "$appdir/usr/plugins/platformthemes/KDEPlasmaPlatformTheme6.so"
    copy_from_qt "$qt_plugins/styles/breeze6.so" "$appdir/usr/plugins/styles/breeze6.so"
    # KDE's list of installed programs is a cache file in ~/.cache, named the
    # same for every version of KDE Frameworks. The version in here cannot read
    # what a newer desktop writes, and then finds no program for View/Edit. So
    # its copy of the library gets a file name of its own, of the same length.
    # KDESYCOCA would do that too, but every program started from here inherits it.
    # linuxdeploy keeps a library that is already in place.
    local service=$appdir/usr/lib/libKF6Service.so.6
    install -Dm644 "$("$QMAKE" -query QT_INSTALL_LIBS)/libKF6Service.so.6" "$service"
    if [[ $(LC_ALL=C grep -aoF ksycoca6 "$service" | wc -l) != 1 ]]; then
        echo "The name of KDE's program cache is not where it was in libKF6Service." >&2
        exit 1
    fi
    LC_ALL=C sed -i 's/ksycoca6/fileclaw/' "$service"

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
    cd "$out"
    rm -f "$OUTPUT"
    "$tools/linuxdeploy-x86_64.AppImage" --appdir "$appdir" \
        --deploy-deps-only "$appdir/usr/qml/org/kde" \
        --deploy-deps-only "$appdir/usr/plugins/kf6" \
        --deploy-deps-only "$appdir/usr/plugins/kf6/kio" \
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
    # Only the output directory is writable. Build as the caller after installing packages.
    # shellcheck disable=SC2016
    "$engine" run --rm -v "$repo:/input:ro" -v "$out:/src/build/appimage:rw" \
        -e "BUILD_UID=$(id -u)" -e "BUILD_GID=$(id -g)" -w /src "$image" bash -ec '
        export RUSTUP_HOME=/opt/fileclaw-rust
        /input/tools/appimage.sh deps
        chmod -R a+rX "$RUSTUP_HOME"
        export HOME=/tmp/builder
        mkdir "$HOME"
        # cxx-qt creates .qmlls.ini alongside Cargo.toml. Give it a disposable source tree.
        cp -r /input/{Cargo.toml,Cargo.lock,LICENSE,README.md,rust,qml,data,tools} /src/
        chown "$BUILD_UID:$BUILD_GID" "$HOME" /src /src/rust/bridge /src/rust/qml-tests
        exec setpriv --reuid="$BUILD_UID" --regid="$BUILD_GID" --clear-groups tools/appimage.sh package'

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
