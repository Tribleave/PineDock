#!/usr/bin/env bash
# Run exclusively in a disposable user installation.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp/试用 Home" XDG_DATA_HOME="$tmp/data"
mkdir -p "$HOME" "$XDG_DATA_HOME/pinedock-v2"
touch "$XDG_DATA_HOME/pinedock-v2/keep"
packaging/install.sh
"$HOME/.local/bin/pinedock" --version
"$HOME/.local/lib/pinedock/bin/pinedock-desktop" --version
"$HOME/.local/lib/pinedock/bin/pinedock-tui" --version
test -s "$XDG_DATA_HOME/applications/pinedock.desktop"
if packaging/install.sh 2>/dev/null; then exit 1; fi
"$HOME/.local/lib/pinedock/packaging/uninstall.sh"
test ! -e "$HOME/.local/lib/pinedock"
test ! -L "$HOME/.local/bin/pinedock"
test ! -L "$XDG_DATA_HOME/applications/pinedock.desktop"
test -f "$XDG_DATA_HOME/pinedock-v2/keep"
