# <img src="data/icons/fileclaw.svg" alt="" width="40" height="40" align="top"> FileClaw

[![License: GPL v3 or later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![CI](https://github.com/mm-linux/FileClaw/actions/workflows/ci.yml/badge.svg)](https://github.com/mm-linux/FileClaw/actions/workflows/ci.yml)

**An SFTP client for KDE Plasma.**

FileClaw uses the classic two-pane layout: your computer's files on the left,
the server's files on the right, and the transfers below. It fits in with the
rest of your Plasma desktop and works with SFTP only.

> **Early development.** Expect rough edges and changes between releases.
> Feedback and bug reports are very welcome.

![The main window](screenshots/main-window.png)

| Site Manager | Transfer queue |
|---|---|
| ![The Site Manager](screenshots/site-manager.png) | ![The transfer queue](screenshots/transfers.png) |
| **Settings** | **Site import** |
| ![Settings](screenshots/settings.png) | ![Importing saved sites](screenshots/import.png) |

## Features

- **Quick connections:** type a server, user and password or key, and connect.
- **Safe first contact:** FileClaw shows who the server says it is before you
  log in, and warns you if that ever changes.
- **Two file panes:** browse, create, rename and delete on both sides. Large
  folders stay quick to open and sort.
- **Back and forward with your mouse:** the side buttons on your mouse go back
  and forward through the folders you visited, in whichever pane is under the
  pointer. Each side keeps its own history.
- **Transfer queue:** upload and download files and whole folders, then pause,
  reorder, cancel or retry them.
- **No half-finished files:** a file only appears under its real name once it
  has arrived in full.
- **Existing files:** choose to overwrite, rename, skip or resume, once or for
  all of them.
- **Site Manager:** save your servers in folders. Passwords can be kept in your
  desktop's password storage or asked for each time.
- **Tabs:** connect to several servers at once.
- **Site import:** bring in saved sites from an XML site export.
- **At home on Plasma:** drag and drop with your file manager, your desktop's
  look and screen-reader support.

## Download

Download the AppImage from the
[releases page](https://github.com/mm-linux/FileClaw/releases). It runs on
distributions with glibc 2.43 or newer, such as Arch Linux,
Fedora 44 and Ubuntu 26.04. Make it executable and start it:

```sh
chmod +x FileClaw-*-x86_64.AppImage
./FileClaw-*-x86_64.AppImage
```

Each release lists a SHA-256 checksum for the AppImage in `SHA256SUMS`.

### Build it yourself

On Arch Linux and Arch-based distributions:

```sh
sudo pacman -S --needed kio kirigami kservice qt6-base qt6-declarative rust
cargo build --release
QT_QUICK_CONTROLS_STYLE=org.kde.desktop target/release/fileclaw
```

To install it as a package instead, run `makepkg -si` in this folder.

To build the AppImage, run `tools/appimage.sh`. It builds in an Ubuntu 26.04
container with Docker or Podman and writes the AppImage to `build/appimage/`.

To run the tests:

```sh
cargo test --workspace
cargo run -p fileclaw-qml-tests
```

## Support

Found a bug or have a question? Open an
[issue on GitHub](https://github.com/mm-linux/FileClaw/issues).

## License

FileClaw is free software under the
[GNU General Public License, version 3 or later](LICENSE).
