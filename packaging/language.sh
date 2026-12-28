# SPDX-License-Identifier: MIT
# Use the system message locale before the application has opened preferences.
pinedock_message() {
    if [[ ${LC_ALL:-${LC_MESSAGES:-${LANG:-}}} == zh* ]]; then
        printf '%s\n' "$1"
    else
        printf '%s\n' "$2"
    fi
}
