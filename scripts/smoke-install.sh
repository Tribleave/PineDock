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
desktop="$XDG_DATA_HOME/applications/pinedock.desktop"
icon="$HOME/.local/lib/pinedock/assets/pinedock.svg"
test -s "$desktop"
test "$(grep '^Icon=' "$desktop")" = "Icon=$icon"
test -s "$icon"
test "$XDG_DATA_HOME/icons/hicolor/scalable/apps/pinedock.svg" -ef "$icon"
if command -v desktop-file-validate >/dev/null; then
    desktop-file-validate "$desktop"
fi
if packaging/install.sh 2>/dev/null; then exit 1; fi
app="$HOME/.local/lib/pinedock"
before=$(stat -c %i "$app")
cp -- "$app/pinedock.desktop" "$tmp/original"
printf '# local change\n' >> "$app/pinedock.desktop"
if packaging/install.sh --upgrade 2>/dev/null; then exit 1; fi
test "$(stat -c %i "$app")" = "$before"
test -z "$(find "$HOME/.local/lib" -maxdepth 1 -name '.pinedock-install-*' -print -quit)"
cmp -s "$app/pinedock.desktop" "$tmp/original" && exit 1
cp -- "$tmp/original" "$app/pinedock.desktop"
packaging/install.sh --upgrade
test "$(stat -c %i "$app")" != "$before"
previous=("$HOME"/.local/lib/.pinedock-install-*/app)
test "${#previous[@]}" = 1
test "$(stat -c %i "${previous[0]}")" = "$before"
test -f "$XDG_DATA_HOME/pinedock-v2/keep"
"$app/packaging/uninstall.sh"
test ! -e "$HOME/.local/lib/pinedock"
test ! -L "$HOME/.local/bin/pinedock"
test ! -L "$XDG_DATA_HOME/applications/pinedock.desktop"
test ! -L "$XDG_DATA_HOME/icons/hicolor/scalable/apps/pinedock.svg"
test -f "$XDG_DATA_HOME/pinedock-v2/keep"
