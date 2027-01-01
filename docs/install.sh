#!/bin/sh
# Installs Kinwire, or its newer version, for the person who runs it. Nothing here needs an administrator.
#
#   curl -fsSL https://alternativelua.github.io/kinwire/install.sh | sh                  the command line
#   curl -fsSL https://alternativelua.github.io/kinwire/install.sh | sh -s -- --app      the app, which has that as well
#
# --pre takes the newest version even if it is a pre-release, which the app always does, as it is a preview itself.
# --version 1.0.0-alpha takes that version.
set -eu

app=no
pre=no
version=
while [ $# -gt 0 ]; do
    case $1 in
        --app) app=yes; pre=yes ;;
        --pre) pre=yes ;;
        --version) shift; version=${1:?say which version} ;;
        *) echo "install.sh knows --app, --pre and --version, and not $1" >&2; exit 1 ;;
    esac
    shift
done

fail() { echo "Kinwire was not installed: $1" >&2; exit 1; }

case "$(uname -s) $(uname -m)" in
    "Darwin arm64") system=macos-arm64 ;;
    "Darwin x86_64")
        # A terminal can pretend to be an Intel Mac on Apple silicon.
        [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] || fail "there is no version for a Mac with an Intel processor"
        system=macos-arm64 ;;
    "Linux x86_64") system=linux-x86_64 ;;
    *) fail "there is no version for $(uname -s) on $(uname -m) yet" ;;
esac

site=https://github.com/AlternativeLua/kinwire/releases
if [ -z "$version" ] && [ "$pre" = yes ] && [ -z "${KINWIRE_FROM:-}" ]; then
    # The link to the latest one leaves out pre-releases.
    newest=https://api.github.com/repos/AlternativeLua/kinwire/releases?per_page=1
    version=$(curl -fsSL "$newest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -1)
    [ -n "$version" ] || fail "the newest version could not be looked up. Try again, or name one with --version"
fi
if [ -n "$version" ]; then from=$site/download/v${version#v}; else from=$site/latest/download; fi
# For trying an installer before it is published.
from=${KINWIRE_FROM:-$from}

case "$app $system" in
    "yes macos-arm64") file=kinwire-app-$system.dmg ;;
    yes*) file=kinwire-app-$system.tar.gz ;;
    *) file=kinwire-$system.tar.gz ;;
esac

work=$(mktemp -d)
mounted=
clean() {
    [ -z "$mounted" ] || hdiutil detach -quiet "$mounted" || true
    rm -rf "$work"
}
trap clean EXIT
trap 'exit 1' INT TERM

echo "Getting $file"
curl -fsSL -o "$work/$file" "$from/$file" || fail "$from/$file could not be loaded"
curl -fsSL -o "$work/sum" "$from/$file.sha256" || fail "its checksum could not be loaded"
wanted=$(cut -d ' ' -f 1 "$work/sum")
if command -v sha256sum > /dev/null; then is=$(sha256sum "$work/$file"); else is=$(shasum -a 256 "$work/$file"); fi
[ "$wanted" = "$(echo "$is" | cut -d ' ' -f 1)" ] || fail "$file is not what was published. Try again"

bin=$HOME/.local/bin
mkdir -p "$bin"
# Beside the old one first, so that one that runs right now is never half written.
put() { cp "$1" "$2.new" && chmod 755 "$2.new" && mv -f "$2.new" "$2"; }

if [ "$file" = "kinwire-app-macos-arm64.dmg" ]; then
    mkdir "$work/image"
    hdiutil attach -quiet -nobrowse -readonly -mountpoint "$work/image" "$work/$file" || fail "the disk image does not open"
    mounted=$work/image
    apps=/Applications
    [ -w "$apps" ] || { apps=$HOME/Applications; mkdir -p "$apps"; }
    rm -rf "$apps/Kinwire.app.new"
    cp -R "$mounted/Kinwire.app" "$apps/Kinwire.app.new"
    rm -rf "$apps/Kinwire.app"
    mv "$apps/Kinwire.app.new" "$apps/Kinwire.app"
    ln -sf "$apps/Kinwire.app/Contents/MacOS/kinwire" "$bin/kinwire"
    open="Open Kinwire from $apps"
else
    mkdir "$work/inside"
    tar -C "$work/inside" -xzf "$work/$file"
    put "$work/inside/kinwire" "$bin/kinwire"
    open="Open it in your project's folder with: kinwire"
    if [ "$app" = yes ]; then
        share=${XDG_DATA_HOME:-$HOME/.local/share}
        mkdir -p "$share/applications" "$share/icons/hicolor/scalable/apps"
        cp "$work/inside/kinwire.svg" "$share/icons/hicolor/scalable/apps/kinwire.svg"
        # The menus of the system do not know the PATH of a shell.
        sed "s|^Exec=.*|Exec=\"$bin/kinwire\" app|" "$work/inside/kinwire.desktop" > "$share/applications/kinwire.desktop"
        command -v update-desktop-database > /dev/null && update-desktop-database -q "$share/applications" || true
        open="Open Kinwire from your apps, or with: kinwire app"
        # A program that lacks something says so only when it is opened, which nobody sees from a menu.
        missing=$(ldd "$bin/kinwire" 2>/dev/null | sed -n 's/^[[:space:]]*\([^ ]*\) => not found$/\1/p' | tr '\n' ' ')
        ldconfig -p 2>/dev/null | grep -q libvulkan.so.1 || missing="${missing}libvulkan.so.1"
        if [ -n "$missing" ]; then
            echo "The window also needs: $missing"
            echo "On Ubuntu or Debian: sudo apt install libfontconfig1 libwayland-client0 libxkbcommon0 libxkbcommon-x11-0 libxcb1 libvulkan1 mesa-vulkan-drivers"
        fi
    fi
fi

echo "Kinwire $("$bin/kinwire" --version | cut -d ' ' -f 2) is installed."
case ":$PATH:" in
    *":$bin:"*) ;;
    *)
        line='export PATH="$HOME/.local/bin:$PATH"'
        case "${SHELL##*/}" in
            zsh) rc=$HOME/.zshrc ;;
            bash) if [ "$(uname -s)" = Darwin ]; then rc=$HOME/.bash_profile; else rc=$HOME/.bashrc; fi ;;
            fish) rc=$HOME/.config/fish/conf.d/kinwire.fish; line='fish_add_path -g ~/.local/bin' ;;
            *) rc= ;;
        esac
        if [ -n "$rc" ]; then
            mkdir -p "$(dirname "$rc")"
            grep -qsF "$line" "$rc" || printf '\n# Added by Kinwire, so that its command is found\n%s\n' "$line" >> "$rc"
            echo "New terminals find it, as $rc names its folder now."
        else
            echo "Add $bin to your PATH, so that agents find it."
        fi ;;
esac
first=$(command -v kinwire || true)
if [ -n "$first" ] && [ "$first" != "$bin/kinwire" ]; then
    echo "Another one at $first comes first on your PATH. Remove it, or agents go on with that one."
fi
echo "$open"
