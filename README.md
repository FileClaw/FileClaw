# <img src="data/icons/fileclaw.svg" alt="" width="40" height="40" align="top"> FileClaw

[![License: GPL v3 or later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**FileClaw is an SFTP client for KDE Plasma.** It pairs a familiar two-pane
file browser with a transfer queue and integrates with your desktop’s password
manager and preferred editor.

[Download the AppImage](https://github.com/mm-linux/FileClaw/releases) ·
[Report a bug](https://github.com/mm-linux/FileClaw/issues)

FileClaw is in early development. The AppImage requires x86-64 Linux with
glibc 2.43 or newer.

![FileClaw’s main window](screenshots/main-window.png)

## Features

- Native back and forward navigation with mouse thumb buttons 4 and 5, with
  separate folder history for each pane
- Multiple server connections in tabs
- Site Manager with folders and XML import
- Password and SSH key authentication, proxy support and SSH jump hosts
- Drag-and-drop transfers between FileClaw and your file manager
- A transfer queue with pause, resume, priorities and retries
- Optional parallel uploads and downloads of a single large file over multiple SSH connections
- Remote file editing with a prompt to upload saved changes

FileClaw supports SFTP only. FTP and FTPS are unsupported.

### Parallel transfers

Downloads and uploads each have three modes. **Off** uses one connection and
is the default. **Fixed** requests 2–6 connections. **Automatic** starts
with one and tests additional connections up to your limit. The queue
shows the active count and why a transfer is using fewer connections.
Existing multi-connection settings stay in Fixed mode.

- Set downloads in **Settings → Transfers → Downloads**. Interrupted downloads
  resume by checking completed ranges.
- Set uploads in **Site Manager → Transfer Settings** and reconnect. You can
  disable parallel transfers in both directions for a site. The strictest
  limits among connected tabs for that site apply.

Both directions default to a 256 MiB minimum file size. Extra connections
require unattended SSH key authentication and count toward the site limit.
On high-latency links, try **Fixed** with four connections first.
**Automatic** is experimental. It avoids extra logins on fast local links,
backs off when other transfers need the site and can take several seconds
to find a useful connection count. See the [performance comparison](tools/transfer-bench/results/adaptive/README.md).

FileClaw tests random writes on a disposable file in the target directory.
If the server fails the test, the upload uses one connection. Parallel uploads
read the entire staged file back before publication. This consumes about one
file’s worth of download traffic and can slow down transfers on fast local
networks. See the [upload measurements](tools/transfer-bench/results/uploads/README.md).

## Screenshots

| Site Manager | Transfer queue |
|---|---|
| ![The Site Manager](screenshots/site-manager.png) | ![The transfer queue](screenshots/transfers.png) |
| **Settings** | **Site import** |
| ![Settings](screenshots/settings.png) | ![Importing saved sites](screenshots/import.png) |

## License

FileClaw is free software under the
[GNU General Public License, version 3 or later](LICENSE).
