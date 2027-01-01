#!/bin/sh
# Installs the programs from a release archive, or what "cargo build --release"
# produced. Run as root.
# Optional: PREFIX (default /usr/local), DESTDIR (for packaging).
set -eu

PREFIX=${PREFIX:-/usr/local}
DESTDIR=${DESTDIR:-}
HELPER=$PREFIX/libexec/hidedgpu-helper
cd "$(dirname "$0")"

fail() {
    echo "install.sh: $1" >&2
    exit 1
}

# Release archives contain bin/; the source code does not.
BUILT=target/release
[ -d bin ] && BUILT=bin
[ -x $BUILT/hidedgpu ] && [ -x $BUILT/hidedgpu-helper ] ||
    fail 'build first, as your own user: cargo build --release'
# The path of the helper is compiled in, so that nothing can redirect it.
grep -qaF "$HELPER" $BUILT/hidedgpu ||
    fail "this build expects another PREFIX. Rebuild with: HIDEDGPU_HELPER=$HELPER cargo build --release"
[ -n "$DESTDIR" ] || [ "$(id -u)" -eq 0 ] || fail 'run this with sudo'

put() { # mode, source, destination
    install -Dm "$1" "$2" "$DESTDIR$3"
    echo "  $3"
}
fill() { # source, destination
    mkdir -p "$DESTDIR$(dirname "$2")"
    sed -e "s|@HELPER@|$HELPER|g" -e "s|@BINDIR@|$PREFIX/bin|g" "$1" >"$DESTDIR$2"
    chmod 644 "$DESTDIR$2"
    echo "  $2"
}

echo 'Installing:'
put 755 $BUILT/hidedgpu "$PREFIX/bin/hidedgpu"
put 755 $BUILT/hidedgpu-helper "$HELPER"
put 644 data/hidedgpu.desktop "$PREFIX/share/applications/hidedgpu.desktop"
for icon in available available-symbolic hidden hidden-symbolic; do
    put 644 "data/hidedgpu-$icon.svg" "$PREFIX/share/icons/hicolor/scalable/status/hidedgpu-$icon.svg"
done
# polkit and tmpfiles.d only look in fixed places.
fill data/io.github.hidedgpu.policy.in /usr/share/polkit-1/actions/io.github.hidedgpu.policy
if [ -d /usr/lib/tmpfiles.d ]; then
    put 644 data/hidedgpu.tmpfiles.conf /usr/lib/tmpfiles.d/hidedgpu.conf
fi
# Each applet is a few small files, and harmless without its desktop.
plasmoid=$PREFIX/share/plasma/plasmoids/io.github.hidedgpu
put 644 shell/plasma/metadata.json "$plasmoid/metadata.json"
fill shell/plasma/contents/ui/main.qml "$plasmoid/contents/ui/main.qml"
extension=$PREFIX/share/gnome-shell/extensions/hidedgpu@hidedgpu.github.io
put 644 shell/gnome/metadata.json "$extension/metadata.json"
fill shell/gnome/extension.js "$extension/extension.js"

if [ -z "$DESTDIR" ]; then
    mkdir -p /run/hidedgpu
    chmod 755 /run/hidedgpu
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -qtf "$PREFIX/share/icons/hicolor" 2>/dev/null || true
    fi
    command -v pkexec >/dev/null 2>&1 ||
        echo 'Note: pkexec is missing. Install polkit (Debian and Ubuntu: the "pkexec" package).'
fi
echo 'Done. Next, run: hidedgpu check'
