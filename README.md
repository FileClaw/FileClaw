# <img src="data/icons/fileclaw.svg" alt="" width="40" height="40" align="top"> FileClaw

[![License: GPL v3 or later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**FileClaw is an SFTP client for KDE Plasma**, inspired by
[FileZilla](https://filezilla-project.org/) and built to feel familiar to
anyone who has used it. It pairs a two-pane file browser with a transfer queue
and integrates with your desktop’s password manager and preferred editor.

[Download the AppImage](https://github.com/FileClaw/FileClaw/releases/latest) ·
[Report a bug](https://github.com/FileClaw/FileClaw/issues)

![FileClaw’s main window](screenshots/main-window.png)

## Features

- Native back and forward navigation with mouse thumb buttons 4 and 5, with
  separate folder history for each pane
- Multiple server connections in tabs
- Site Manager with folders, FileClaw site and bookmark import/export, and
  SFTP imports from FileZilla XML and WinSCP INI
- Password and SSH key authentication, proxy support and SSH jump hosts
- Drag-and-drop transfers between FileClaw and your file manager
- A transfer queue with pause, resume, priorities and retries
- Parallel transfers of multiple files, with up to 3 at a time by default and
  up to 10 in **Settings → Transfers**
- Optional parallel uploads and downloads of a single large file over multiple SSH connections
- Remote file editing with a prompt to upload saved changes
- Remote file search by name across subfolders, using the server's `find` where the
  account can run commands and SFTP alone elsewhere

## Screenshots

| Site Manager | Transfer queue |
|---|---|
| ![The Site Manager](screenshots/site-manager.png) | ![The transfer queue](screenshots/transfers.png) |
| **Settings** | **Site import** |
| ![Settings](screenshots/settings.png) | ![Importing saved sites](screenshots/import.png) |

## License

FileClaw is free software under the
[GNU General Public License, version 3 or later](LICENSE).
