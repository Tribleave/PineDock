#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Refresh the small, theme-independent PNGs embedded in the D-Bus menu.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
mkdir -p tui/icons
draw_icon() {
  printf '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g stroke-linecap="round" stroke-linejoin="round">%s</g></svg>' \
    "$2" | rsvg-convert -w 48 -h 48 -o "tui/icons/$1.png"
}
rsvg-convert -w 48 -h 48 -o tui/icons/open.png assets/pinedock.svg
draw_icon folder '<path fill="#8176eb" d="M1 6q0-2 2-2h6l2.5 2.5H21q2 0 2 2V18q0 2-2 2H3q-2 0-2-2Z"/><path d="M2 9h20v9q0 2-2 2H4q-2 0-2-2Z" fill="#9288f8"/>'
draw_icon lazy '<path fill="#0ca895" d="M1 6q0-2 2-2h6l2.5 2.5H21q2 0 2 2V18q0 2-2 2H3q-2 0-2-2Z"/><path d="M6.5 11h11l-2.5-2.5m2.5 7h-11L9 18" stroke="white" fill="none" stroke-width="2"/>'
draw_icon readonly '<path fill="#7976ea" d="M1 6q0-2 2-2h6l2.5 2.5H21q2 0 2 2V18q0 2-2 2H3q-2 0-2-2Z"/><path d="M9.5 13v-2a2.5 2.5 0 0 1 5 0v2" stroke="white" fill="none" stroke-width="1.8"/><rect x="7.5" y="12" width="9" height="5.5" rx="1.5" fill="white"/>'
draw_icon connect '<rect x="2" y="3" width="20" height="8" rx="2" fill="#8176eb"/><rect x="2" y="13" width="20" height="8" rx="2" fill="#0ca895"/><path d="M6 7h1m-1 10h1" stroke="white" stroke-width="2.5"/>'
draw_icon tasks '<path d="M3 8h18l-5-5m5 13H3l5 5" stroke="#0ca895" fill="none" stroke-width="2.6"/>'
draw_icon review '<circle cx="12" cy="12" r="10" fill="#de8528"/><path d="M12 6.5v7m0 4v-.3" stroke="white" stroke-width="2.6"/>'
draw_icon quit '<path d="M6.5 5.6a8.7 8.7 0 1 0 11 0M12 2v9" stroke="#8996b3" fill="none" stroke-width="2.6"/>'
