# Builds FileClaw from this checkout: run `makepkg -si` in this folder.

pkgname=fileclaw
pkgver=0.5.0
pkgrel=1
pkgdesc='SFTP client for the Plasma desktop'
arch=('x86_64' 'aarch64')
url='https://github.com/FileClaw/FileClaw'
license=('GPL-3.0-or-later')
depends=(
  'gcc-libs'
  'glibc'
  'kcoreaddons'
  'kdbusaddons'
  'kio'
  'kirigami'
  'kservice'
  'kwindowsystem'
  'qqc2-desktop-style'
  'qt6-base'
  'qt6-declarative'
)
makedepends=('cargo' 'pkgconf')
options=('!lto')

_checkout() {
  cd "$startdir"
}

prepare() {
  _checkout
  export RUSTUP_TOOLCHAIN=stable
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
  _checkout
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR="$srcdir/target"
  # The generated C++ headers name their own paths in assertions.
  export CXXFLAGS+=" -ffile-prefix-map=$srcdir=/usr/src/debug/$pkgname"
  cargo build --frozen --release --bin fileclaw
}

check() {
  _checkout
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR="$srcdir/target"
  cargo test --frozen --release --workspace --exclude fileclaw-qml-tests
}

package() {
  _checkout
  install -Dm755 "$srcdir/target/release/fileclaw" "$pkgdir/usr/bin/fileclaw"
  install -Dm644 data/fileclaw.desktop "$pkgdir/usr/share/applications/fileclaw.desktop"
  install -Dm644 data/icons/fileclaw.svg "$pkgdir/usr/share/icons/hicolor/scalable/apps/fileclaw.svg"
}
