#!/bin/sh
# Makes the disk image that is downloaded, with Kinwire.app and a way into the Applications folder:
#   packaging/mac/dmg.sh target/release/kinwire kinwire-app-macos-arm64.dmg
set -eu
program=$1
to=$2
app=$("$(dirname "$0")/app.sh" "$program" | tail -1)
cd "$(dirname "$0")/../.."
inside=$(mktemp -d)
cp -R "$app" "$inside/"
ln -s /Applications "$inside/Applications"
rm -f "$to"
hdiutil create -quiet -volname Kinwire -srcfolder "$inside" -format UDZO "$to"
rm -r "$inside"
echo "$to"
