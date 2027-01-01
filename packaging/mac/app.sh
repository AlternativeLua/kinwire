#!/bin/sh
# Makes target/Kinwire.app, for the Dock and the Applications folder. Another program than a fresh build can be given:
#   packaging/mac/app.sh target/debug/kinwire
set -eu
cd "$(dirname "$0")/../.."
program=${1:-}
if [ -z "$program" ]; then
    cargo build --release --locked --features gui
    program=target/release/kinwire
fi
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# A Mac only takes numbers here.
version=${version%%-*}
app=target/Kinwire.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp "$program" "$app/Contents/MacOS/kinwire"
# The icon in every size the system asks for, from the one drawing.
icons=$(mktemp -d)/kinwire.iconset
mkdir -p "$icons" "$app/Contents/Resources"
for size in 16 32 128 256 512; do
    sips -s format png -z $size $size packaging/icon.svg --out "$icons/icon_${size}x$size.png" > /dev/null
    sips -s format png -z $((size * 2)) $((size * 2)) packaging/icon.svg --out "$icons/icon_${size}x$size@2x.png" > /dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/kinwire.icns"
rm -r "$(dirname "$icons")"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>kinwire</string>
    <key>CFBundleIconFile</key><string>kinwire</string>
    <key>CFBundleIdentifier</key><string>io.github.alternativelua.kinwire</string>
    <key>CFBundleName</key><string>Kinwire</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
# Signed for this computer only, or the system asks for its permissions again after every build.
codesign --force --sign - "$app"
echo "$app"
