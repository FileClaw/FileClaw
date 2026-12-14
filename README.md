# <img src="data/icons/fileclaw.svg" alt="" width="40" height="40" align="top"> FileClaw

[![License: GPL v3 or later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![CI](https://github.com/mm-linux/FileClaw/actions/workflows/ci.yml/badge.svg)](https://github.com/mm-linux/FileClaw/actions/workflows/ci.yml)

**A native Plasma 6 SFTP client for people who know FileZilla.**

FileClaw keeps the layout and workflow FileZilla users rely on: Quickconnect
and the message log at the top, local files on the left, remote files on the
right and the transfer queue below. It is built with Rust, CXX-Qt and
Kirigami. It supports SFTP only; FTP and FTPS are not planned.

> **Early development, version 0.1.0.** There is no release yet. Feedback and
> bug reports are very welcome.

## Features

- **Quickconnect:** a hostname, IPv6 address or `sftp://` address, with a
  password prompt or a key file. A bare hostname uses SFTP on port 22.
- **Host keys:** the server's SHA-256 fingerprint is shown before any
  credentials are sent. Trust it once or save it, and get a clear warning if a
  saved key changes.
- **Two file panes:** path fields with history, lazy directory trees,
  multi-selection, hidden files, create, rename and confirmed delete. Sorting
  by name, size, type, date, permissions or owner runs in Rust and stays fast
  in folders with 100,000 entries.
- **Transfer queue:** upload and download files and folders, add to the queue,
  pause, prioritize, cancel and retry. Files are written beside the
  destination and renamed into place only when complete.
- **Conflicts:** ask, overwrite, rename, skip or resume, set separately for
  uploads and downloads, with an apply-to-all choice.
- **Site Manager:** folders of saved sites with starting folders and
  per-site limits. Passwords can be kept in the desktop's secret storage, or
  asked for on each connection.
- **Tabs:** several connections at once, sharing one queue, restored at the
  next start if you want.
- **FileZilla import:** bring your SFTP sites over from a FileZilla 3 Site
  Manager export, with a preview before anything is saved.
- **Desktop:** drag and drop between panes and from Dolphin, keyboard
  shortcuts that match FileZilla, KDE styling and screen-reader labels.

## Download

There is no release yet. Until there is, build FileClaw from source. It needs
Plasma 6 with Qt 6.9 or newer, Kirigami and KIO from KDE Frameworks 6, Extra
CMake Modules, CMake, Ninja and Rust 1.89 or newer. Development and CI use
CachyOS and Arch Linux, where this installs everything:

```sh
sudo pacman -S --needed cmake extra-cmake-modules kio kirigami kservice ninja qt6-base qt6-declarative rust
```

Then build and start it from the checkout:

```sh
cmake -S . -B build -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build build --target fileclaw
QT_QUICK_CONTROLS_STYLE=org.kde.desktop build/fileclaw
```

## Support

- Bugs and questions: [GitHub Issues](https://github.com/mm-linux/FileClaw/issues)

## Contributing

The SFTP engine is in [rust/sftp](rust/sftp), application logic without Qt in
[rust/core](rust/core), the CXX-Qt bridge in [rust/bridge](rust/bridge), the
interface in [qml](qml) and desktop integration in [cpp](cpp). Run the same
checks as CI before sending a change:

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cmake --build build --target qml_tests file_list_model_test desktop_bridge_test
QT_QPA_PLATFORM=offscreen LC_ALL=en_US.UTF-8 build/qml_tests -input tests
QT_QPA_PLATFORM=offscreen build/file_list_model_test
QT_QPA_PLATFORM=offscreen build/desktop_bridge_test
```

## License

FileClaw is free software under the
[GNU General Public License, version 3 or later](LICENSE) (`GPL-3.0-or-later`).

FileClaw is an independent project, not affiliated with or endorsed by the
FileZilla project.
