#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
source packaging/paths.sh
upgrade=0
if (( $# )); then
    [[ $# == 1 && $1 == --upgrade ]] || die "用法 install.sh [--upgrade]" "Usage install.sh [--upgrade]"
    command -v python3 >/dev/null || die "原地升级需要 Python 3。" "Upgrading in place needs Python 3."
    upgrade=1
else
    for path in "$app" "${links[@]}"; do
        [[ ! -e $path && ! -L $path ]] || die "已存在 $path。升级请运行 ./packaging/install.sh --upgrade" "Already exists at $path. Run ./packaging/install.sh --upgrade to update."
    done
fi
# Exec supports double quoting, but desktop launchers also interpret field codes.
case "$launcher" in
    *[$'\n\r\t"\\`$%=']*) die "主目录中含桌面启动器无法安全识别的字符，请直接运行程序。" "The desktop launcher cannot safely use this home path. Run the program directly." ;;
esac
for file in pinedock-linux bin/pinedock-desktop bin/pinedock-tui assets/pinedock.svg \
            packaging/pinedock.desktop packaging/pinedock.service LICENSE sproto/LICENSE sproto/LICENSE-drive-native; do
    [[ -f $file && ! -L $file ]] || die "缺少 $file，请使用完整的发行包或先构建。" "Missing $file. Download a complete release or build the project first."
done
mkdir -p -- "$local_base/lib"
# Only this private staging directory is removed on failure.
stage=$(mktemp -d -- "$local_base/lib/.pinedock-install-XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
tree=$stage/app
mkdir -m 700 -- "$tree"
shopt -s nullglob
payload=(pinedock-linux bin/pinedock-desktop bin/pinedock-tui bin/pinedock-fuse*.so
         assets packaging LICENSE* sproto/LICENSE* NOTICE* THIRD_PARTY* THIRD-PARTY* README* CHANGELOG*)
for dir in notices licenses docs; do
    if [[ -d $dir ]]; then payload+=("$dir"); fi
done
cp -R --no-dereference --parents -- "${payload[@]}" "$tree/"
[[ -z $(find "$tree" ! -type f ! -type d -print -quit) ]] || die "安装包内含符号链接或特殊文件，安装已取消。" "Installation stopped because the package contains symbolic links or special files."
find "$tree" -depth -mindepth 1 -type d -empty -delete
chmod 755 "$tree"/{pinedock-linux,bin/pinedock-desktop,bin/pinedock-tui,packaging/install.sh,packaging/uninstall.sh}
while IFS= read -r line; do
    if [[ $line == Exec=* ]]; then
        printf 'Exec="%s" --gui\n' "$launcher"
    elif [[ $line == Icon=* ]]; then
        # A running Qt launcher may not see a newly installed theme icon.
        # An absolute Icon path is literal, even when HOME contains spaces.
        printf 'Icon=%s\n' "$app/assets/pinedock.svg"
    else
        printf '%s\n' "$line"
    fi
done < "$tree/packaging/pinedock.desktop" > "$tree/pinedock.desktop"
# Kept inside the replaceable installation. Opting in links this file from
# XDG_CONFIG_HOME on desktops without a systemd graphical session.
cat > "$tree/pinedock-autostart.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=PineDock
Exec="$launcher" --daemon
Icon=$app/assets/pinedock.svg
Terminal=false
StartupNotify=false
EOF
(
    cd -- "$tree"
    # This identifies the manifest format shared by 0.9 and newer clients.
    printf 'PineDock-0.9\0%s\0' "$data"
    find . -type f -print0 | xargs -0 -r sha256sum --zero --
) > "$stage/manifest"
mv -- "$stage/manifest" "$tree/.pinedock-files"
if (( upgrade )); then
    # Only discard our original staging tree on refusal. After an exchange it
    # contains the previous installation, even if the restart failed.
    candidate=$(stat -Lc '%d:%i' -- "$tree")
    trap - EXIT
    result=0
    python3 -I packaging/upgrade.py "$tree" || result=$?
    if (( result )) && [[ ! -L $tree && -d $tree && ! -e $stage/preferences.json &&
                          $(stat -Lc '%d:%i' -- "$tree") == "$candidate" ]]; then
        rm -rf -- "$tree"
        rmdir -- "$stage" 2>/dev/null || true
    fi
    exit "$result"
fi
for link in "${links[@]}"; do mkdir -p -- "$(dirname -- "$link")"; done
mv -T -n -- "$tree" "$app"
[[ ! -e $tree ]] || die "安装目录已存在，未覆盖 $app。" "Installation directory already exists at $app."
for i in "${!links[@]}"; do
    if ! ln -sT -- "${targets[i]}" "${links[i]}"; then
        pinedock_message '创建启动入口失败，正在撤销安装。' 'Could not create launcher. Rolling back installation.' >&2
        "$app/packaging/uninstall.sh"
        exit 1
    fi
done
pinedock_message "已安装 PineDock。可从应用菜单启动，或运行 \"$launcher\" --gui" "PineDock installed. Launch from the app menu or run \"$launcher\" --gui"
