#!/bin/bash
# Opens the real window on Linux and takes a picture of it: once where the system draws a frame around it (X11), and once where it
# does not (Wayland).
set -eu
mkdir -p shots
program=$PWD/target/debug/kinwire
shots=$PWD/shots
open_it() {
    local name=$1
    export KINWIRE_HOME
    KINWIRE_HOME=$(mktemp -d)
    ( sleep 12; echo "screenshot $shots/$name.png"; sleep 2; echo quit; sleep 2 ) |
        GPUI_KIT_DRIVER=stdin GPUI_KIT_DRIVER_SIZE=1180x760 timeout 60 "$program" app > "shots/$name.log" 2>&1 || echo "it ended with $?" >> "shots/$name.log"
    "$program" stop > /dev/null 2>&1 || true
    cat "shots/$name.log"
    test -s "shots/$name.png"
}
xvfb=$(mktemp -d)
Xvfb :99 -screen 0 1400x900x24 > "$xvfb/log" 2>&1 &
sleep 2
env -u WAYLAND_DISPLAY true
( unset WAYLAND_DISPLAY; DISPLAY=:99 open_it x11 )
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
chmod 700 "$XDG_RUNTIME_DIR"
weston --backend=headless --width=1400 --height=900 --socket=kinwire --idle-time=0 > shots/weston.log 2>&1 &
sleep 3
( unset DISPLAY; WAYLAND_DISPLAY=kinwire open_it wayland )
