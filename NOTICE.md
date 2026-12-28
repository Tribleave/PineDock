# PineDock credits

PineDock is independent software, developed with AI assistance. Synology and Synology Drive are trademarks of their respective owners. This project has no affiliation with Synology and includes no Synology client binary or logo.

| Component | Origin | License |
| --- | --- | --- |
| Application, cache, interfaces, illustrations, demo and FUSE bridge | PineDock contributors | [MIT](LICENSE) |
| Native protocol adaptation | [Drive Native, commit 407cf47](https://github.com/Austrust/drive-native/tree/407cf47dc81a1923fe3b0583be43707fa9ca90b1/crates/sproto) | [MIT](sproto/LICENSE-drive-native) |
| Original protocol implementation | [sproto by Miguel Piedrafita](https://github.com/m1guelpf/sproto/tree/c683cc946a9b999fa0d7e18aabc7a5e657b5a8a6) | [MIT](sproto/LICENSE) |
| PDF rendering | [Mozilla PDF.js](https://github.com/mozilla/pdf.js) | Apache-2.0, with bundled font and CMap licenses |
| Interface icons | [Lucide](https://lucide.dev/license) | ISC and MIT |
| Desktop | [Tauri](https://github.com/tauri-apps/tauri), [Vue](https://github.com/vuejs/core) | MIT or Apache-2.0 for Tauri, MIT for Vue |
| Terminal | [Ratatui](https://github.com/ratatui/ratatui), [Crossterm](https://github.com/crossterm-rs/crossterm) | MIT |

See [protocol changes](sproto/README.md) for the upstream modifications. Cargo.lock and frontend/package-lock.json identify the dependency versions. System libraries such as GTK, WebKitGTK and libfuse are supplied by the host. Binary redistributions should include the original license texts and a matching notices directory. [Rebuilding third-party notices](scripts/NOTICES.md) explains the process.
