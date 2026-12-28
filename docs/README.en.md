# PineDock

[简体中文](../README.md) · [Build on Linux](LINUX.md) · [Report a bug](https://github.com/Tribleave/PineDock/issues/new/choose)

An on-demand Synology Drive client for Linux. Browse folders, pin files for offline access, upload individual files and synchronize a folder pair. The Tauri desktop and Ratatui terminal share one Rust engine and one local cache. Run one client at a time.

![PineDock desktop with sample files](home.png)

In 0.3, opening several files from a recent directory listing reuses the same metadata for up to 25 seconds. Downloads still require matching file identity, version, size and checksum. Slow transfers no longer hold the shared database lock. [Regression tests and upgrade notes (Chinese)](../CHANGELOG.md)

> [!IMPORTANT]
> This development preview can write to your NAS. The offline demo and FUSE mount remain read-only. Real NAS compatibility and kernel mounts still need hardware testing. Begin with backed-up test files. Never point two sync clients at the same local folder.

## Upload and two-way sync in 0.4

Version 0.4.1 remembers unresolved conflicts and uncertain folder uploads across restarts. Automatic scans can reuse local hashes for unchanged files on supported filesystems. Both directory trees are still enumerated. See [design decisions and measurements in Chinese](SYNC-DESIGN.md).

In a writable Drive folder, select **上传文件** or press `u` to upload a new file. A name collision skips the upload. Choose **双向同步** or press `y` to pair the current remote folder with a local folder. Check both paths and the preview before approving. The preview may download files to verify equal content.

New files and one-sided edits propagate in either direction. Conflicting edits and one-sided deletions are skipped. Folder sync skips dotfiles. Old content is retained in `.pinedock-history` under the local folder. This history has no size limit. Uploads are read back for verification. An uncertain receipt stops the task, so check the server before retrying.

The default is a single run. Opt in to checks every five minutes while the app is open. In the terminal press `t` and confirm with `y`, then Shift+Y to stop future checks. Only one automatic pair is active at a time. Switching accounts or spaces, exiting or a transfer error stops the task. See the [sync guide in Chinese](SYNC.md).

## Build

Install Rust 1.89 or newer, Cargo, a C toolchain and Make. The desktop build also needs Node.js 22.12 or newer, npm, GTK 3 and WebKitGTK 4.1 development headers. [Linux dependencies](LINUX.md) lists packages for Arch, Debian, Ubuntu and Fedora.

```sh
git clone https://github.com/Tribleave/PineDock.git
cd PineDock
make tui
./pinedock-linux --tui --demo
```

Press `q` to quit. The terminal has no graphical runtime dependency. Use `make desktop` and `./pinedock-linux --gui --demo` for the desktop client. Both interfaces currently use Chinese labels. For optional read-only mounts, install FUSE 3.12+ and run `make fuse`. Run `make test` for synthetic tests and `./pinedock-linux --doctor` to inspect runtime dependencies.

![Terminal client](terminal.png)

## Connect and browse

Select **连接 NAS** or press `c` in the terminal. Use a directly reachable address, a system-trusted TLS certificate, and the Drive service port, normally 6690. An optional certificate hostname and one-time code can be supplied. There is no QuickConnect relay. The application opens the previous profile offline after a restart.

Folders are listed on demand. Reading a file fetches its full contents. Thumbnailers and indexers can trigger downloads through a mounted filesystem. Pin with `p`, export to a new file with `x`, search with `/`, and show help with `?`. Pinned versions survive cache cleanup and can exceed the default 2 GiB budget.

Cache data, usernames and metadata live under `$XDG_DATA_HOME/pinedock-v2`, usually `~/.local/share/pinedock-v2`. Version 0.4 reuses the 0.2 and 0.3 data directory. Unindexed regular files found in the object directory are preserved and reported separately across all spaces, outside the limit. Cached content is unencrypted. Passwords and one-time codes are not persisted in the profile. Keep exported copies outside sync folders to avoid accidental uploads.

Independent, AI-assisted software under the [MIT license](../LICENSE). PineDock adapts the native protocol from [Drive Native](https://github.com/Austrust/drive-native) and [sproto](https://github.com/m1guelpf/sproto). See [credits](../NOTICE.md) and [security reporting](../SECURITY.md).
