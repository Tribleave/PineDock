# SPDX-License-Identifier: MIT
# Shared paths for the two per-user scripts. Bash and GNU coreutils are required.
source "$(dirname -- "${BASH_SOURCE[0]}")/language.sh"
die() { pinedock_message "$1" "$2" >&2; exit 1; }
(( EUID != 0 )) || die "请使用普通用户运行，无需 sudo。" "Run as an ordinary user without sudo."
[[ ${HOME:-} == /* && $HOME != / ]] || die "请使用绝对路径 HOME。" "HOME must be an absolute path."
local_base=$HOME/.local
data=${XDG_DATA_HOME:-$local_base/share}
[[ $data == /* ]] || die "请使用绝对路径 XDG_DATA_HOME。" "XDG_DATA_HOME must be an absolute path."
app=$local_base/lib/pinedock
launcher=$local_base/bin/pinedock
manifest=$app/.pinedock-files
links=("$launcher" "$data/icons/hicolor/scalable/apps/pinedock.svg" "$data/applications/pinedock.desktop")
targets=("$app/pinedock-linux" "$app/assets/pinedock.svg" "$app/pinedock.desktop")
