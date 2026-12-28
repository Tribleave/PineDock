#!/bin/sh
# SPDX-License-Identifier: MIT
set -eu
src=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
out=${1:-"$src/../bin/pinedock-fuse.so"}
mkdir -p -- "$(dirname -- "$out")"
pkg-config --atleast-version=3.12 fuse3 || { echo '需要 fuse3 >= 3.12 和 pkgconf' >&2; exit 1; }
# shellcheck disable=SC2046
"${CC:-cc}" -std=c11 -Wall -Wextra -O2 -shared -fPIC -Wl,-z,relro,-z,now,-z,defs \
    $(pkg-config --cflags fuse3) "$src/bridge.c" -o "$out" $(pkg-config --libs fuse3)
