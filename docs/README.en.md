# PineDock

[简体中文](../README.md) · [Download for Linux x86_64](https://github.com/Tribleave/PineDock/releases/download/v0.9.2/PineDock-0.9.2-linux-x86_64.tar.gz) · [Roadmap](../ROADMAP.md) · [Release notes](https://github.com/Tribleave/PineDock/releases/latest) · [Report an issue](https://github.com/Tribleave/PineDock/issues/new/choose)

PineDock is an independent Synology Drive client for Linux. Browse your personal files and team folders together, mount them on demand, or keep selected folders in sync. The Tauri desktop app and Ratatui terminal share one Rust engine, local cache and settings. Both interfaces support English and Simplified Chinese.

Click a folder to expand it in place. Use the arrow keys to move through the tree. Drag a header divider to resize the columns or double-click to reset. Hover over a status icon for details. When Drive reports a change, PineDock reloads the open folder and expanded branches in the affected space. It also checks when you return to the window. If notifications are unavailable it checks every 20 seconds. Press Ctrl+R for an immediate refresh.

The desktop reader opens PDFs inside PineDock. Use the arrow keys to turn pages, zoom to read small type and press Ctrl+F to search across pages. The first open downloads the full file. The bundled PDF.js viewer reads local data in chunks and can reopen a cached copy offline. Search requires a text layer.

![Choose personal and team folders after signing in to a synthetic server](spaces.png)

## Start here

Download the Linux archive and `SHA256SUMS` from the same release. Run the commands below from the download directory.

```sh
grep '  PineDock-0.9.2-linux-x86_64.tar.gz$' SHA256SUMS | sha256sum -c -
tar -xzf PineDock-0.9.2-linux-x86_64.tar.gz
cd PineDock-0.9.2-linux-x86_64
./pinedock-linux --doctor
./pinedock-linux --gui
```

Use `./pinedock-linux --tui` on a headless machine. The launcher selects the terminal automatically if a graphical session is unavailable. Both executables target x86_64 Linux with glibc 2.34 or newer. The desktop needs GTK 3 and WebKitGTK 4.1. File manager mounts additionally require libfuse3 3.12+, `fusermount3` and access to `/dev/fuse`. A working desktop, FUSE and Node.js are all optional for terminal use.

To add a desktop entry and `~/.local/bin/pinedock`, run `./packaging/install.sh` as your regular user. To uninstall, unmount your folders, exit the client, stop the service and run `~/.local/lib/pinedock/packaging/uninstall.sh`. The uninstaller preserves preferences, cached data, downloads and files you modified.

### In-place upgrades in the 0.10 development build

Run `./packaging/install.sh --upgrade` from the new build as the same user. This requires Python 3 and, for mounted folders, `fuser` from psmisc. Close open files and finish sync jobs first. The installer checks the current installation, keeps the previous files and a preferences backup, and restarts the service if it was running. Mounts briefly disconnect. When upgrading from 0.9.2, sign in once more.

After installation, turn on **Start at login** in [Preferences → General](autostart.en.png). PineDock will run in the background when you sign in to your Linux desktop. Turning it off leaves the current mounts running. Use `pinedock --autostart on`, `off` or `status` from a terminal.

Select [**Stay signed in**](stay-signed-in.en.png) to let PineDock store its session in your Linux Secret Service keyring via `/usr/bin/secret-tool`. Passwords and verification codes are never saved. Toggle this in Preferences or press `Shift+K` in the terminal. Restarting restores only the on-demand mounts that were active. If the network is unavailable, PineDock retries in the background. Use **Retry now** or press `r` in the terminal to reconnect sooner. Unlock a locked keyring before retrying. Expired sessions require a fresh sign-in. Full sync jobs require separate approval.

### Connect to your NAS

On first setup, `./pinedock-linux --gui --import-drive` looks for existing local Synology Drive connections. With one eligible profile, the app verifies the server and goes straight to the password field. With several profiles, it lets you choose. Ordinary launches require an explicit click to import.

1. Enter a reachable hostname or IP address and the Drive port (default 6690). If the certificate uses a different DNS name, enter that name under Advanced. The TLS chain must be trusted by the system. QuickConnect relay connections are unavailable.
2. Enter your username and password. PineDock asks for a verification code only when Drive requests one. On the desktop, you can import supported direct TLS connection details from a local Synology Drive installation. The importer checks the recorded server identity and certificate. It does not reuse passwords or login sessions.
3. Choose your personal space and any number of team folders. The server must allow sync and downloads. Read-only spaces are marked.
4. To wait until later, choose **Browse first** (terminal key `b`) and use **Folder settings → Edit** in the library. To configure now, open **Set up folders** and choose a remote folder, mode and local destination for each row. New connections start with read-only mounts, or **Browse only** if FUSE is unavailable. The next sign-in to the same account brings back your settings. When offline, PineDock opens the local library if its directory index is available. Clearing the index brings you back to the connection page. Signing in never starts a full scan.

![Read personal files on demand and sync a separate team folder](folders.en.png)

**NAS** shows the folder inside the selected space. **Local** shows the full Linux path. Choose **Change** to select a different directory or the pencil to rename the last component of a default path. To switch from a shared mount saved by an earlier release, unmount it, then select **Reconnect and configure** in Folder settings.

Listing reads metadata. The first preview, pin, export or file read downloads the file. Reopening the same cached version reuses the local copy. On restart, saved metadata and cached files remain available offline. Sign in again to refresh them.

When a narrow tile leaves little room, sign-in switches to one column. In the library, use the top-left button to show the sidebar and press Esc to close it. Right-click a file or folder, use the ellipsis or press Shift+F10. Preview, pin, save a copy, copy a path or open the containing folder in a file manager or terminal.

### Mount several folders

| Mode | Local destination | Behavior |
| --- | --- | --- |
| Read-only mount | A folder such as `~/PineDock/Personal` | Browse in your file manager or terminal. Reading a file downloads its content. |
| On-demand sync | An empty directory such as `~/PineDock/Reports` | Read on demand and save changes directly in the mount. New files and folders are sent to the NAS. |
| Full sync | A separate folder such as `~/PineDock/Projects` | Keep full copies in a regular local directory. Review changes before starting. |
| Browse only | None | Read files inside PineDock. |
| Manual uploads | None | Choose individual files to add to the remote folder. |

Use **Add folder** for several paths in one space. Select the remote folder in the tree. Click the local path to pick a directory, or click the pencil to rename the default folder under `~/PineDock`. Each mount has its own destination. A single remote folder may have several read-only mounts.

In **Folder settings**, open each location in a file manager or a terminal. To edit an active folder, unmount it or stop its task. You can leave other folders running. Removing a mapping keeps your files. Thumbnails and indexers can trigger downloads. Legacy shared mounts remain available until you configure folders again.

### Tune concurrency

In Advanced during sign-in, or in **Preferences → General**, choose 3–16 connections. The limit applies at the next sign-in and covers all selected spaces. PineDock inherits the [protocol library's default of five](https://github.com/Austrust/drive-native/blob/407cf47dc81a1923fe3b0583be43707fa9ca90b1/crates/sproto/src/client.rs#L138-L144). File transfers can occupy up to three of those five slots, leaving two available for directory and other requests. Use **Reset to 5** to restore the default. Editing the connection count alone leaves cached files untouched. Changes in the sign-in wizard are saved only after a space opens successfully. The pool grows on demand. All spaces share one additional connection for long polling. Increasing this limit does not split one large file into parallel downloads.

The cache has a shared 2 GiB soft limit by default. Pinned versions can exceed it. Synced folders, history, untracked objects and temporary files need additional disk space. Cached data, local history, user names and metadata are stored without additional encryption. The default data directory is `~/.local/share/pinedock-v2` under `XDG_DATA_HOME`. Passwords and one-time codes are never saved to preferences.

## Upload and two-way sync

For everyday editing, choose **On-demand sync** on a writable folder. Mount it at an empty local directory. In an existing session, use **Folder settings → Edit**, save your changes, then mount the folder. Open this same location in a file manager, terminal or editor. Listing and opening an existing file without reading or editing it transfers no file content. The first read downloads that file. PineDock writes back a modified file at `fsync` or close.

PineDock checks the file identity and revision before an update. It keeps a copy of the prior version under `history/`. An interrupted save, a conflict or a lost receipt can leave local edits under `pending/`. Both directories normally live in `~/.local/share/pinedock-v2/`. Each edit contains `data` and an `info.json` with its original path. Cache eviction leaves both directories alone. These copies take extra space and are retained until you remove them.

The writable mount supports file creation, in-place edits, append, truncation, directory creation and renaming to an unused name. PineDock stages same-directory saves from GIO and GNU `sed -i`. New `.tmp` and `.part` files also stay local until renamed. Replacing the original requires the same parent, file identity and revision observed at creation. Use Ctrl+Shift+N to create a folder, F2 to rename, or Delete to open a move-to-trash confirmation. Open the original parent folder and click the trash icon to restore an item. Restoring to an occupied name is blocked. Arbitrary rename-over, offline writeback and some editors' save patterns are unsupported.

### Recover an interrupted save in 0.10

Open [**Folder settings → Edits to recover**](recovery.en.png), or press `Shift+D` in the terminal. Select the edit by space, path, time and size. An interrupted draft may contain only part of the file.

| Action | Key | Result |
| --- | --- | --- |
| Save draft as… | `x` | Save a new local copy outside managed folders, even when offline. The draft stays pending. |
| Compare with NAS | `v` | Check the selected file. For matching sizes, fetch and verify the remote content. |
| Archive draft | `a` | Available after a match. Recheck the remote identity and version before archiving. |
| Keep both / Save and archive | `b` | Keep the remote file unchanged. Export a new local copy before archiving. |

PineDock never resends a pending write automatically. Archived drafts stay under `history/recovered-…/`. A known pending edit pauses only its affected writable mount on restart. PineDock tries to resume that mount after its last draft has been resolved. If the record cannot be attributed, read-only mounts can still resume.

Trash moves the NAS object to a hidden sibling name. It stays on the NAS, occupies space and affects other users of that folder. It does not use the DSM recycle bin. Names over 184 UTF-8 bytes may be shortened. KDE KIO and GIO can use the local trash index on an active mount. Emptying desktop trash cannot purge the remote objects.

Use **Manual uploads** to add individual files. Choose **Full sync** for a complete local copy, then start it explicitly in **Folder settings**. You can browse during the comparison and select **Cancel scan**, or press Esc in the terminal. Review the first plan before transferring files. Older two-way pairs keep their full-copy semantics and never become writable mounts on upgrade. The following table describes full sync and manual uploads.

| Change | Action |
| --- | --- |
| Single-file upload | Create a new file. Skip an existing name. |
| New files or empty folders | Copy them to the other side. |
| One side changed since a confirmed sync | Save the previous content and update the other side. |
| Different files at first pairing, both sides edited, or a type mismatch | Report a conflict and leave both originals in place. |
| Verified move or rename | Show the source and destination for individual approval. |
| A previously paired file disappears | Keep the other copy by default. An explicitly approved recycle renames the remaining item in its original directory. |
| Uncertain write result | Reconcile first. Stop if the result cannot be verified. |

Full sync keeps complete copies in a regular local directory. Keep its folders outside other sync clients, the cache and the mount. Tasks may span multiple spaces and have independent watchers, progress and error states. Local roots must be disjoint. Within a space, remote roots must also be disjoint. The scheduler takes turns among due jobs. A long transfer can delay the next job. Switching browser spaces leaves approved jobs running. Reconnecting or choosing offline mode stops them.

Automatic sync propagates new items and one-sided edits after approval. Moves and recycling still require separate review. Hidden entries such as `.git` and `.env` are skipped. Keep independent backups. Real-device checks cover on-demand reading, personal and team mounts, change signals and one reversible rename of an empty file. Writeback, desktop trash, conflicts and experimental delta transfer were tested with synthetic servers. See the [readiness checklist (Chinese)](READINESS.md). Server-side revision checks and delta compatibility can vary by Drive Server version.

### Verifying Linux file operations

Run `make tui fuse check-mount` on a Linux host with user FUSE access. For KDE, install CMake and the Qt 6 and KF6 KIO development packages, then run `make check-kio`. The tests operate on temporary directories and a loopback peer.

## Terminal shortcuts

| Keys | Action |
| --- | --- |
| `c`, Tab, Enter | Sign in, move through the form and submit |
| Space, Enter | Select spaces and set up folders |
| `1`–`5`, `e`, `a`, `x` | Choose read-only, on-demand sync, browse, manual uploads or full sync. Edit, add or remove a mapping |
| `s`, `o` | Switch spaces or disconnect and browse offline |
| `Shift+L`, `Shift+C` | Change language or shared connection limit |
| `Shift+M`, `m` | Open folder settings. Use `m` on a row to mount or unmount it |
| Enter, Esc, `/`, `r` | Open, go back, filter or refresh |
| `p`, `x`, `l` | Pin, export or set the global cache limit |
| `u`, `y`, `t` | Upload, review the configured pair or manage jobs |
| `n`, `?`, `q` | Notifications, keyboard help or quit |

## Background service and notifications

The desktop starts or reuses a per-user background service. Close the window to leave your session, mounts and approved jobs running. In the tray menu or under **Local folders** in the sidebar, select a mounted folder to open its local path in your default file manager. Select **Open PineDock** to return to the app. If your desktop has no tray, reopen PineDock from the application launcher.

Select **Quit PineDock** in the tray, space menu or sign-in menu to unmount folders and stop the service. Close any open editors first. You can also run `./pinedock-linux --gui --quit`. In 0.9.2, restarting the service requires a new sign-in and approval. For terminal-only use, start `./pinedock-linux --daemon` separately if jobs should outlive the TUI. Use `--status` to inspect the service and `--stop-daemon` to stop it.

Sync attention alerts are enabled by default. Transfer summaries and daily GitHub release checks are opt-in. PineDock uses the current desktop's freedesktop notification service and avoids including file names, server addresses or account names. It never installs updates automatically.

## Build and test

Use Rust 1.89+, a C toolchain and GNU Make. The desktop build also requires Node.js 22.13+, npm, GTK 3 and WebKitGTK 4.1 development libraries. See the [distribution package lists](LINUX.md). Build individual components with `make tui`, `make desktop` or `make fuse`, or run `make all`. The explicit `--demo` flag opens a local fixture for development.

`make test` runs Rust tests. With both clients and FUSE built, `make check-resume` exercises a private keyring, restores mounts and tests rollback on a failed upgrade. With the terminal built, `make check-connect` exercises new accounts and multiple spaces through a local TLS peer and pseudo-terminal. `make check-sync` checks sync and patch interoperability with `rdiff`. `make check-notifications` uses a private D-Bus session. `make check-mount` needs kernel FUSE support. `make check-background` uses a private tray host, Xvfb and two kernel mounts to test closing, reopening and quitting. None of these tests require NAS credentials.

PineDock is MIT-licensed and builds on [Drive Native](https://github.com/Austrust/drive-native) and [sproto](https://github.com/m1guelpf/sproto). See [third-party notices](../NOTICE.md) and [private security reporting](../SECURITY.md). This community project uses AI-assisted development and is unaffiliated with Synology.
