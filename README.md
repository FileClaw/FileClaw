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

## Proxy authentication

FileClaw saves proxy passwords separately for each proxy type, host, port and
user. If you previously saved a proxy password in the shared wallet entry,
enter it again in Settings. Switching proxies retains old credentials. To delete
them, select **Remove saved passwords for previous proxies** under Settings →
Passwords and apply. This also removes the shared entry. Disable the proxy
first to remove all saved proxy passwords. SSH jump
host passwords are saved after a successful connection and tied to the
verified jump host key.

When a user name is set, remote HTTP CONNECT and SOCKS5 proxies must accept
TLS with a certificate trusted by the bundled public roots. FileClaw stops
if the TLS handshake fails. Numeric loopback addresses such as
`127.0.0.1` and `::1` use the local proxy protocol without TLS.
An SSH jump host is another option for a remote proxy.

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
The builder pins the container image, Rust toolchain and Ubuntu package snapshot.
When refreshing the snapshot, update its date and corresponding Unix timestamp
in the script together. The release includes the package versions and lockfile
digest in `build-info.txt` alongside the AppImage. To check that the
packaged application can render a window offscreen, run
`bash tools/smoke-appimage.sh build/appimage/FileClaw-<version>-x86_64.AppImage`
with the version you built.

To run the tests:

```sh
cargo test --workspace
cargo run -p fileclaw-qml-tests
python3 tests/test_release.py
```

The release checks need PyYAML. For live SFTP and proxy tests, run
`bash tools/integration.sh` as a regular user with OpenSSH client and server
tools installed. It starts temporary loopback services with disposable keys.

Run `bash tools/desktop-tests.sh` as a regular user with D-Bus, GNOME Keyring,
dbus-python and PyGObject installed. It uses a temporary home and private
session bus with a disposable keyring and a simulated power manager.

## Transfer verification

FileClaw checks local upload sources using file identity, size and high-resolution
timestamps. Some SFTP servers only report modification times to the second.
For ordinary downloads, enable **Verify downloads by reading the remote file
again** in transfer settings to detect changes that preserve size and time.
This uses a second download pass. FileClaw always performs this check when
resuming a download or opening a remote file for editing.

Before replacing an edited file, FileClaw compares the latest remote contents
with the version originally opened. SFTP cannot combine this comparison and
the final rename into a single atomic operation.

## Large directories

When browsing a remote directory, FileClaw stops reading if the listing exceeds
100,000 entries or 64 MiB of filenames and text metadata. It reports an error
instead of showing a partial listing. These limits exclude fixed per-entry
storage and network buffers.

## Large folder transfers

FileClaw scans a folder before adding its contents to the queue. Each scan
allows up to 100,000 entries, 128 levels of nesting and 64 MiB of path data.
The path budget excludes object storage and network buffers. If a scan exceeds a limit, split the transfer into smaller subfolders.

## Support

Found a bug or have a question? Open an
[issue on GitHub](https://github.com/mm-linux/FileClaw/issues).

## License

FileClaw is free software under the
[GNU General Public License, version 3 or later](LICENSE).
