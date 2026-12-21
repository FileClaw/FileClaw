# <img src="data/icons/fileclaw.svg" alt="" width="40" height="40" align="top"> FileClaw

[![License: GPL v3 or later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**FileClaw is an SFTP client for KDE Plasma**, inspired by
[FileZilla](https://filezilla-project.org/) and built to feel familiar to
anyone who has used it. It pairs a two-pane file browser with a transfer queue
and integrates with your desktop’s password manager and preferred editor.
(FileClaw is not affiliated with the FileZilla project.)

[Download the AppImage](https://github.com/mm-linux/FileClaw/releases) ·
[Report a bug](https://github.com/mm-linux/FileClaw/issues)

FileClaw is in early development. The AppImage requires x86-64 Linux with
glibc 2.43 or newer.

![FileClaw’s main window](screenshots/main-window.png)

## Features

- Native back and forward navigation with mouse thumb buttons 4 and 5, with
  separate folder history for each pane
- Multiple server connections in tabs
- Site Manager with folders and import of FileZilla’s exported sites
- Password and SSH key authentication, proxy support and SSH jump hosts
- Drag-and-drop transfers between FileClaw and your file manager
- A transfer queue with pause, resume, priorities and retries
- Optional parallel uploads and downloads of a single large file over multiple SSH connections
- Remote file editing with a prompt to upload saved changes

## Screenshots

| Site Manager | Transfer queue |
|---|---|
| ![The Site Manager](screenshots/site-manager.png) | ![The transfer queue](screenshots/transfers.png) |
| **Settings** | **Site import** |
| ![Settings](screenshots/settings.png) | ![Importing saved sites](screenshots/import.png) |

## License

FileClaw is free software under the
[GNU General Public License, version 3 or later](LICENSE).
