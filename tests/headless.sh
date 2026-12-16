#!/usr/bin/env bash
# Only use disposable displays, a private bus, and a temporary XDG home.
set -euo pipefail
cd "$(dirname "$0")/.."
binary=$(realpath "${1:-target/debug/wd}")
test -x "$binary"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp" XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data"
export XDG_STATE_HOME="$tmp/state" XDG_CACHE_HOME="$tmp/cache" XDG_RUNTIME_DIR="$tmp/run"
export GSETTINGS_BACKEND=memory GTK_A11Y=none GSK_RENDERER=cairo NO_AT_BRIDGE=1
export XDG_CURRENT_DESKTOP=WDTest GIO_USE_VFS=local
mkdir -m 700 "$XDG_RUNTIME_DIR"
unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS XAUTHORITY
# Reject an accidental network lookup during development. Tests use WordNet.
test -r /usr/share/wordnet/index.noun || { echo 'Install wordnet-base first.' >&2; exit 1; }
export XDG_SESSION_TYPE=x11 GDK_BACKEND=x11
timeout 100 dbus-run-session --config-file=tests/session.conf -- \
    xvfb-run -a -s '-screen 0 1200x900x24 -nolisten tcp' \
    /usr/bin/python3 tests/desktop.py "$binary" x11
if [[ ${WD_TEST_WAYLAND:-0} == 1 ]]; then
    export XDG_SESSION_TYPE=wayland GDK_BACKEND=wayland WAYLAND_DISPLAY=wd-headless
    timeout 100 dbus-run-session --config-file=tests/session.conf -- \
        /usr/bin/python3 tests/desktop.py "$binary" wayland
fi
