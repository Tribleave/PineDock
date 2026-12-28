# PineDock

[简体中文](../README.md) · [Build on Linux](LINUX.md) · [Report a bug](https://github.com/Tribleave/PineDock/issues/new/choose)

A read-only, on-demand Synology Drive client for Linux. Browse folders in a Tauri desktop window or a Ratatui terminal, pin individual files for offline access, and export local copies. Both interfaces share one Rust engine and one local cache. Run one client at a time.

![PineDock desktop with sample files](home.png)

In 0.3, opening several files from a recent directory listing reuses the same metadata for up to 25 seconds. Downloads still require matching file identity, version, size and checksum. Slow transfers no longer hold the shared database lock. [Regression tests and upgrade notes (Chinese)](../CHANGELOG.md)

> [!IMPORTANT]
> This is a development preview. The embedded demo needs no credentials. Real NAS authentication and kernel FUSE mounts still need hardware testing. For initial testing, use a separate read-only account and an empty mountpoint outside your existing sync folders.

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

Select **连接 NAS** or press `c` in the terminal. Use a directly reachable address, a system-trusted TLS certificate, and the Drive service port, normally 6690. An optional certificate hostname and one-time code can be supplied. There is no QuickConnect relay or upload path. The application opens the previous profile offline after a restart.

Folders are listed on demand. Reading a file fetches its full contents. Thumbnailers and indexers can trigger downloads through a mounted filesystem. Pin with `p`, export to a new file with `x`, search with `/`, and show help with `?`. Pinned versions survive cache cleanup and can exceed the default 2 GiB budget.

Cache data, usernames and metadata live under `$XDG_DATA_HOME/pinedock-v2`, usually `~/.local/share/pinedock-v2`. Version 0.3 reuses the 0.2 data directory. Unindexed regular files found in the object directory are preserved and reported separately across all spaces, outside the limit. Cached content is unencrypted. Passwords and one-time codes are not persisted in the profile. A separate copy of a file can be edited locally, with no write-back to the server.

Independent, AI-assisted software under the [MIT license](../LICENSE). PineDock adapts the read-only protocol from [Drive Native](https://github.com/Austrust/drive-native) and [sproto](https://github.com/m1guelpf/sproto). See [credits](../NOTICE.md) and [security reporting](../SECURITY.md).
