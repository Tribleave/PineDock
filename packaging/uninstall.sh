#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/paths.sh"
[[ ! -L $app && -f $manifest && ! -L $manifest ]] || die "找不到有效的用户安装清单，未删除文件。" "No valid installation manifest found. No files removed."
exec 3< "$manifest"
IFS= read -r -d '' signature <&3 && [[ $signature == PineDock-0.[23456789] ]] || die "安装清单无效。" "Invalid installation manifest."
IFS= read -r -d '' original <&3 && [[ $original == "$data" ]] || die "请使用与安装时相同的 XDG_DATA_HOME。" "Use the same XDG_DATA_HOME as during installation."
candidates=()
digests=()
directories=()
while IFS= read -r -d '' row <&3; do
    hash=${row:0:64}
    name=${row:68}
    [[ $hash =~ ^[a-f0-9]{64}$ && ${row:64:4} == '  ./' && -n $name ]] || die "安装清单格式异常。" "Malformed installation manifest."
    case "/$name/" in *//*|*/../*|*/./*|/.pinedock-files/) die "清单路径异常。" "Invalid manifest path." ;; esac
    file=$app/$name
    folder=${file%/*}
    while [[ $folder == "$app/"* ]]; do
        [[ ! -L $folder ]] || die "安装路径已重定向，未执行卸载。" "Installation path redirected. Uninstall cancelled."
        directories+=("$folder")
        folder=${folder%/*}
    done
    [[ -f $file && ! -L $file ]] || continue
    candidates+=("$file")
    digests+=("$hash")
done
exec 3<&-
# Batch the license files, keeping NUL separators and checking output order.
files=()
if (( ${#candidates[@]} )); then
    index=0
    while IFS= read -r -d '' row; do
        [[ ${row:66} == "${candidates[index]}" ]] || die "核验文件失败。" "File verification failed."
        if [[ ${row:0:64} == "${digests[index]}" ]]; then files+=("${candidates[index]}"); fi
        (( ++index ))
    done < <(printf '%s\0' "${candidates[@]}" | xargs -0 -r sha256sum --zero --)
    (( index == ${#candidates[@]} )) || die "文件读取不完整，未卸载。" "Could not read all files. Uninstall cancelled."
fi
# Registration is opt-in. Keep regular files, other destinations and manual units.
config=${XDG_CONFIG_HOME:-$HOME/.config}
[[ $config == /* ]] || config=$HOME/.config
reload_unit=0
remove_registration() {
    if [[ -L $1 && $(readlink -- "$1") == "$2" ]]; then
        unlink -- "$1"
        if [[ $2 == "$app/packaging/pinedock.service" ]]; then reload_unit=1; fi
    fi
}
remove_registration "$config/autostart/pinedock.desktop" "$app/pinedock-autostart.desktop"
for relative in graphical-session.target.wants/pinedock.service pinedock.service; do
    remove_registration "$config/systemd/user/$relative" "$app/packaging/pinedock.service"
done
if (( reload_unit )) && [[ -n ${XDG_RUNTIME_DIR:-} ]]; then
    timeout 4 systemctl --user daemon-reload >/dev/null 2>&1 || true
fi
for i in "${!links[@]}"; do
    link=${links[i]}
    if [[ -L $link && $(readlink -- "$link") == "${targets[i]}" ]]; then
        unlink -- "$link"
    elif [[ -L $link || -e $link ]]; then
        pinedock_message "保留已改变的入口 $link" "Kept modified launcher $link"
    fi
done
# Never recursively delete the installed tree. Changed and additional files stay.
if (( ${#files[@]} )); then printf '%s\0' "${files[@]}" | xargs -0 -r rm --; fi
unlink -- "$manifest"
if (( ${#directories[@]} )); then
    printf '%s\0' "${directories[@]}" | LC_ALL=C sort -zru | xargs -0 -r rmdir --ignore-fail-on-non-empty -- 2>/dev/null || true
fi
rmdir -- "$app" 2>/dev/null || pinedock_message "安装目录中仍有内容，已保留 $app" "Kept additional files in $app"
pinedock_message '已卸载 PineDock。设置、缓存和下载文件已保留。' 'PineDock uninstalled. Settings, cache and downloads were preserved.'
