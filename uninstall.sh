#!/bin/sh
# Removes what install.sh installed. Run as root, with the same PREFIX.
set -eu

PREFIX=${PREFIX:-/usr/local}
HELPER=$PREFIX/libexec/hidedgpu-helper

[ "$(id -u)" -eq 0 ] || {
    echo 'uninstall.sh: run this with sudo' >&2
    exit 1
}

# Without the tool, a hidden GPU would stay hidden until the next reboot.
if [ -e /run/hidedgpu/state ] && [ -x "$HELPER" ]; then
    echo 'Bringing the GPU back first.'
    "$HELPER" restore || {
        echo 'uninstall.sh: the GPU could not be restored, so nothing was removed.' >&2
        echo 'A reboot also brings it back; then run this again.' >&2
        exit 1
    }
fi

for file in \
    "$PREFIX/bin/hidedgpu" \
    "$HELPER" \
    "$PREFIX/share/applications/hidedgpu.desktop" \
    "$PREFIX/share/icons/hicolor/scalable/status/hidedgpu-available.svg" \
    "$PREFIX/share/icons/hicolor/scalable/status/hidedgpu-available-symbolic.svg" \
    "$PREFIX/share/icons/hicolor/scalable/status/hidedgpu-hidden.svg" \
    "$PREFIX/share/icons/hicolor/scalable/status/hidedgpu-hidden-symbolic.svg" \
    /usr/share/polkit-1/actions/io.github.hidedgpu.policy \
    /usr/lib/tmpfiles.d/hidedgpu.conf \
    "$PREFIX/share/plasma/plasmoids/io.github.hidedgpu/metadata.json" \
    "$PREFIX/share/plasma/plasmoids/io.github.hidedgpu/contents/ui/main.qml" \
    "$PREFIX/share/gnome-shell/extensions/hidedgpu@hidedgpu.github.io/metadata.json" \
    "$PREFIX/share/gnome-shell/extensions/hidedgpu@hidedgpu.github.io/extension.js" \
    /run/hidedgpu/lock; do
    if [ -e "$file" ]; then
        rm -- "$file"
        echo "removed $file"
    fi
done
# Only removes directories that are empty.
rmdir "$PREFIX/share/plasma/plasmoids/io.github.hidedgpu/contents/ui" \
    "$PREFIX/share/plasma/plasmoids/io.github.hidedgpu/contents" \
    "$PREFIX/share/plasma/plasmoids/io.github.hidedgpu" \
    "$PREFIX/share/gnome-shell/extensions/hidedgpu@hidedgpu.github.io" \
    /run/hidedgpu 2>/dev/null || true

cat <<'EOF'
Done. If you installed any of these yourself, remove them too:
  ~/.config/systemd/user/plasma-kwin_wayland.service.d/hidedgpu.conf
  /etc/udev/rules.d/61-mutter-ignore-nvidia.rules
  /etc/polkit-1/rules.d/49-hidedgpu-nopasswd.rules
  /etc/polkit-1/localauthority/50-local.d/hidedgpu-nopasswd.pkla
EOF
