#!/usr/bin/env bash
# Run exclusively in a disposable user installation.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp/试用 Home" XDG_DATA_HOME="$tmp/data" XDG_CONFIG_HOME="$tmp/config"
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
# Simulate a graphical user manager. No real user's services are contacted.
export XDG_RUNTIME_DIR="$tmp/runtime"
mkdir -p "$tmp/stubs" "$XDG_RUNTIME_DIR"
cat > "$tmp/stubs/systemctl" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$XDG_RUNTIME_DIR/manager-log"
case "$*" in
  *'is-active --quiet graphical-session.target') [[ $TEST_SESSION == graphical ]] ;;
  *'daemon-reload') exit 0 ;;
  *'show pinedock.service -p LoadState --value') printf '%s\n' "$TEST_LOAD" ;;
  *'start pinedock.service') [[ $TEST_LOAD == loaded ]] ;;
  *) exit 2 ;;
esac
STUB
chmod +x "$tmp/stubs/systemctl"
export PATH="$tmp/stubs:$PATH" TEST_SESSION=xdg
cli="$HOME/.local/bin/pinedock"
autostart="$XDG_CONFIG_HOME/autostart/pinedock.desktop"
unit="$XDG_CONFIG_HOME/systemd/user/pinedock.service"
wants="$XDG_CONFIG_HOME/systemd/user/graphical-session.target.wants/pinedock.service"
test ! -e "$autostart" && test ! -e "$unit"
"$cli" --autostart status | grep -Fq '"enabled":false'
if "$cli" --autostart on --demo 2>/dev/null; then exit 1; fi
test ! -e "$autostart"
"$cli" --autostart on | grep -Fq '"backend":"xdg"'
test "$autostart" -ef "$app/pinedock-autostart.desktop"
test "$(grep '^Exec=' "$autostart")" = "Exec=\"$cli\" --daemon"
if command -v desktop-file-validate >/dev/null; then
    desktop-file-validate "$autostart"
fi
export TEST_SESSION=graphical
"$cli" --autostart on | grep -Fq '"backend":"xdg"'
test ! -e "$unit"
"$cli" --autostart off | grep -Fq '"enabled":false'
test ! -L "$autostart"
"$cli" --autostart on | grep -Fq '"backend":"systemd"'
test "$unit" -ef "$app/packaging/pinedock.service"
test "$wants" -ef "$unit"
grep -Fxq 'ExecStart=%h/.local/bin/pinedock --daemon' "$unit"
test ! -e "$XDG_DATA_HOME/pinedock-v2/service.sock"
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
"$cli" --autostart status | grep -Fq '"enabled":true'
test "$unit" -ef "$app/packaging/pinedock.service"
test "$wants" -ef "$unit"
"$cli" --autostart off | grep -Fq '"enabled":false'
test ! -L "$wants" && test ! -L "$unit"
"$cli" --autostart on | grep -Fq '"enabled":true'
if grep -Ev ' (is-active --quiet graphical-session.target|daemon-reload)$' "$XDG_RUNTIME_DIR/manager-log"; then exit 1; fi
# An opt-out leaves a running service in this login. If systemd can no
# longer load that unit, upgrading must not re-register it for next login.
cat > "$tmp/stubs/systemd-run" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$XDG_RUNTIME_DIR/transient-log"
STUB
chmod +x "$tmp/stubs/systemd-run"
for load in loaded not-found; do
    TEST_LOAD=$load python3 -B -c 'import runpy; runpy.run_path("packaging/upgrade.py")["launch"]("pinedock.service", ["--daemon"])'
done
test "$(grep -c ' start pinedock.service$' "$XDG_RUNTIME_DIR/manager-log")" = 1
test "$(grep -c -- '--unit=pinedock-session.service .* --daemon$' "$XDG_RUNTIME_DIR/transient-log")" = 1
printf 'Hidden=true\n' > "$autostart"
reloads=$(grep -c ' daemon-reload$' "$XDG_RUNTIME_DIR/manager-log")
"$app/packaging/uninstall.sh"
test "$(grep -c ' daemon-reload$' "$XDG_RUNTIME_DIR/manager-log")" = "$((reloads + 1))"
test ! -L "$wants" && test ! -L "$unit"
grep -Fxq 'Hidden=true' "$autostart"
test ! -e "$HOME/.local/lib/pinedock"
test ! -L "$HOME/.local/bin/pinedock"
test ! -L "$XDG_DATA_HOME/applications/pinedock.desktop"
test ! -L "$XDG_DATA_HOME/icons/hicolor/scalable/apps/pinedock.svg"
test -f "$XDG_DATA_HOME/pinedock-v2/keep"
