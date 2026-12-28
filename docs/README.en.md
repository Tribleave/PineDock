# PineDock

[简体中文](../README.md) · [Build on Linux](LINUX.md) · [Report a bug](https://github.com/Tribleave/PineDock/issues/new/choose)

An on-demand Synology Drive client for Linux. Browse folders, pin files for offline access, upload individual files and synchronize a folder pair. The Tauri desktop and Ratatui terminal share one Rust engine and one local cache. Run one client at a time.

![PineDock desktop with sample files](home.png)

In 0.3, opening several files from a recent directory listing reuses the same metadata for up to 25 seconds. Downloads still require matching file identity, version, size and checksum. Slow transfers no longer hold the shared database lock. [Regression tests and upgrade notes (Chinese)](../CHANGELOG.md)

> [!IMPORTANT]
> This development preview can write to your NAS. The offline demo and FUSE mount remain read-only. Kernel mounting was tested on Ubuntu 24.04 with a loopback TLS peer. Compatibility with real Synology hardware still needs testing. Begin with backed-up test files. Never point two sync clients at the same local folder.

## Upload and two-way sync in 0.6

PineDock remembers unresolved conflicts and uncertain folder uploads across restarts. Automatic jobs monitor local edits with inotify, poll Drive events about every 30 seconds and check the affected directories. Periodic full checks reconcile missed changes. The desktop has file-type filters and quick pin and save controls. Filtering uses the existing listing without reading file contents. See [design decisions and measurements in Chinese](SYNC-DESIGN.md).

In a writable Drive folder, select **上传文件** or press `u` to upload a new file. A name collision skips the upload. Choose **双向同步** or press `y` to pair the current remote folder with a local folder. Check both paths and the preview before approving. The preview may download files to verify equal content.

New files and one-sided edits propagate in either direction. Conflicting edits stay on both sides. A missing item never triggers an automatic removal. Folder sync skips dotfiles. Old content is retained in `.pinedock-history` under the local folder. This history has no size limit. Uploads are read back for verification. An uncertain receipt stops the task, so check the server before retrying.

The default is a single run. In the terminal press `t` on the preview and confirm with `y` for automatic sync. Add more pairs in the same space using disjoint local and remote folders. From the browser press `t` to manage jobs, use the arrow keys to select a job and press `x` then `y` to stop it. Shift+Y stops all jobs. Switching accounts or spaces ends all jobs.

### Reviewing moves

Open **同步任务 → 核对变更** or press `t`, pick a job and press `r`. Compare both paths and the affected count. Check individual renames and recoverable removals. In the terminal use the left and right arrows, Space and `y`, then confirm. All move boxes start unchecked. A confirmation also applies ordinary, nonconflicting transfers. Pending moves require a fresh review even for automatic jobs.

![Reviewing a file rename while leaving NAS recycling unchecked](review.png)

A recycle operation gives the original a hidden name beginning with `.pinedock-recycle-` in its current folder. Before recycling a NAS file, PineDock saves a verified local backup. No permanent deletion request is sent. Stop the job and copy the hidden item or the backup outside the sync folder before restoring. Keep independent backups.

### Experimental delta transfers

A verified older copy can serve as the basis for a versioned download of files at least 1 MiB in size. Sending a patch requires a successful reconstruction with a compatible format in the same authenticated view. PineDock verifies the complete readback against the staged bytes. Unknown formats disable patches for that view for the rest of the session. An ambiguous write is never replayed automatically. These tests demonstrate interoperability with a synthetic TLS peer and `rdiff`. The exact format and concurrent rename behavior on Synology hardware remain unverified.

### Background service

For optional background sync, close any existing UI, run `./pinedock-linux --daemon` in one terminal and launch the GUI or TUI in another. The daemon uses the terminal binary. The UI attaches automatically. Closing the UI keeps approved tasks running while the service is alive. Use `--status` to inspect jobs and `--stop-daemon` to stop the service. Restarting the service requires login and confirmation. Without a daemon, closing the app ends all tasks. See the [sync guide in Chinese](SYNC.md).

### Desktop notifications

Choose **偏好设置 → 通知与更新** or press `n` in the terminal. Press `1`, `2` or `3` to toggle an option, Enter to save and Esc to discard. Press `t` to send a test, or `u` for a manual version check. The same settings apply to both clients and the optional daemon.

By default PineDock alerts you about paused jobs and new unresolved paths. Transfer summaries are opt-in. The freedesktop user bus receives counts without filenames, paths, credentials or NAS addresses. Use `gdbus` or `notify-send` in a desktop session. Headless sync continues without either helper. Run `./pinedock-linux --doctor` to identify the current notification service.

Version checks use `curl` to read the public [GitHub releases API](https://docs.github.com/en/rest/releases/releases#get-the-latest-release) on request or, with explicit opt-in, once a day while running. A newer stable release can trigger a notification. Installation is manual. [Settings screenshot](notifications.png)

## Build

Install Rust 1.89 or newer, Cargo, a C toolchain and Make. The desktop build also needs Node.js 22.12 or newer, npm, GTK 3 and WebKitGTK 4.1 development headers. [Linux dependencies](LINUX.md) lists packages for Arch, Debian, Ubuntu and Fedora.

```sh
git clone https://github.com/Tribleave/PineDock.git
cd PineDock
make tui
./pinedock-linux --tui --demo
```

Press `q` to quit. The terminal has no graphical runtime dependency. Use `make desktop` and `./pinedock-linux --gui --demo` for the desktop client. Both interfaces currently use Chinese labels. For optional read-only mounts, install FUSE 3.12+ and run `make fuse`. Run `make test` for synthetic tests and `./pinedock-linux --doctor` to inspect runtime dependencies. After `make tui`, run `make check-sync` for an isolated loopback TLS test with Python 3.9+, OpenSSL 3 and `rdiff`.

Use `make check-notifications` to test delivery on a private session bus with Python GI, dbus-daemon, gdbus and notify-send. After building the FUSE bridge, `make check-mount` exercises a temporary read-only mount on systems with a working FUSE device and permissions. Both tests use synthetic data.

![Terminal client](terminal.png)

## Connect and browse

Select **连接 NAS** or press `c` in the terminal. Use a directly reachable address, a system-trusted TLS certificate, and the Drive service port, normally 6690. An optional certificate hostname and one-time code can be supplied. There is no QuickConnect relay. The application opens the previous profile offline after a restart.

Folders are listed on demand. Reading a file fetches its full contents. Thumbnailers and indexers can trigger downloads through a mounted filesystem. Pin with `p`, export to a new file with `x`, search with `/`, and show help with `?`. Pinned versions survive cache cleanup and can exceed the default 2 GiB budget.

Cache data, usernames and metadata live under `$XDG_DATA_HOME/pinedock-v2`, usually `~/.local/share/pinedock-v2`. Version 0.6 uses the same data directory as 0.2 through 0.5. Unindexed regular files found in the object directory are preserved and reported separately across all spaces, outside the limit. Cached content is unencrypted. Passwords and one-time codes are not persisted in the profile. Keep exported copies outside sync folders to avoid accidental uploads.

Independent, AI-assisted software under the [MIT license](../LICENSE). PineDock adapts the native protocol from [Drive Native](https://github.com/Austrust/drive-native) and [sproto](https://github.com/m1guelpf/sproto). See [credits](../NOTICE.md) and [security reporting](../SECURITY.md).
