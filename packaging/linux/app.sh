#!/bin/sh
# Makes the archive with the app for Linux: the program, its place in the menus and its icon. docs/install.sh puts them in place.
#   packaging/linux/app.sh target/release/kinwire kinwire-app-linux-x86_64.tar.gz
set -eu
program=$1
to=$2
here=$(dirname "$0")
inside=$(mktemp -d)
cp "$program" "$inside/kinwire"
cp "$here/kinwire.desktop" "$here/../icon.svg" "$inside/"
mv "$inside/icon.svg" "$inside/kinwire.svg"
tar -C "$inside" -czf "$to" kinwire kinwire.desktop kinwire.svg
rm -r "$inside"
echo "$to"
