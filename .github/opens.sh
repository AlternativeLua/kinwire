#!/bin/bash
# Opens the real window on Linux and takes a picture of it: once where the system draws a frame around it (X11), and once where it
# does not (Wayland).
set -eu
mkdir -p shots
program=$PWD/target/debug/kinwire
shots=$PWD/shots
open_it() {
    local name=$1 picture=$2
    export KINWIRE_HOME
    KINWIRE_HOME=$(mktemp -d)
    timeout 40 "$program" app > "shots/$name.log" 2>&1 &
    local app=$!
    sleep 15
    # It still runs, so it did not give up on the way.
    kill -0 "$app"
    (cd "$shots" && eval "$picture") || true
    kill "$app" 2>/dev/null || true
    wait "$app" 2>/dev/null || true
    cat "shots/$name.log"
    test -s "shots/$name.png"
}
xvfb=$(mktemp -d)
Xvfb :99 -screen 0 1400x900x24 > "$xvfb/log" 2>&1 &
sleep 2
( unset WAYLAND_DISPLAY; export DISPLAY=:99; open_it x11 "import -window root x11.png" )
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
chmod 700 "$XDG_RUNTIME_DIR"
# Inside the other one, as it has no mouse and no keyboard by itself, which every real desktop has.
DISPLAY=:99 weston --backend=x11 --width=1380 --height=860 --socket=kinwire --idle-time=0 > shots/weston.log 2>&1 &
sleep 4
( unset DISPLAY; export WAYLAND_DISPLAY=kinwire; open_it wayland "DISPLAY=:99 import -window root wayland.png" )
