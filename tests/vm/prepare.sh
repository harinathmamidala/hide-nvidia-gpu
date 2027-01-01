#!/bin/sh
# Runs as root in the virtual machine: kernel headers, polkit, and a desktop.
set -eux
desktop=${1:-}
. /etc/os-release
export DEBIAN_FRONTEND=noninteractive
case $ID in
ubuntu | debian)
    echo "Acquire::Retries \"6\";" >/etc/apt/apt.conf.d/80-retries
    apt-get update -q
    base='gcc make pciutils'
    if [ "$ID" = ubuntu ]; then base="$base linux-generic"; else base="$base linux-image-amd64 linux-headers-amd64 dbus-user-session"; fi
    if apt-cache show pkexec >/dev/null 2>&1; then base="$base pkexec"; else base="$base policykit-1"; fi
    case $desktop in
    gnome) if [ "$ID" = ubuntu ]; then more='gdm3 gnome-shell ubuntu-session gnome-terminal gnome-shell-extension-appindicator gnome-shell-extension-desktop-icons-ng gnome-shell-extension-ubuntu-dock gjs xserver-xorg xwayland ubuntu-wallpapers'; recommends=--no-install-recommends; else more='gdm3 gnome-session gnome-shell-extension-prefs gnome-backgrounds'; fi ;;
    kde) more='kde-plasma-desktop sddm' ;;
    xfce) more='xfce4 lightdm xfce4-genmon-plugin xserver-xorg mate-polkit' ;;
    cinnamon) more='cinnamon-core lightdm xserver-xorg' ;;
    mate) more='mate-desktop-environment-core lightdm xserver-xorg ayatana-indicator-application mate-indicator-applet' ;;
    lxqt) more='lxqt-core lightdm openbox xserver-xorg lxqt-policykit' ;;
    '') more= ;;
    esac
    # These would run after the clock jumps, and hold up a shutdown.
    systemctl disable --now unattended-upgrades.service apt-daily.timer apt-daily-upgrade.timer || true
    for packages in "$base" "$more"; do
        # Downloads from a busy mirror fail now and then.
        for attempt in 1 2 3 4; do
            apt-get install -qy ${recommends:-} -o Dpkg::Options::=--force-confnew $packages && break
            [ $attempt -lt 4 ] || exit 1
            sleep 15
        done
    done
    ;;
fedora)
    base='kernel kernel-modules kernel-devel gcc make pciutils polkit tar'
    case $desktop in
    gnome) more='gdm gnome-shell gnome-session-wayland-session ptyxis gnome-extensions-app gnome-backgrounds' ;;
    kde) more='plasma-desktop plasma-workspace kwin sddm sddm-wayland-plasma konsole' ;;
    cosmic) more='cosmic-session cosmic-comp cosmic-panel cosmic-applets cosmic-greeter greetd' ;;
    sway) more='sway waybar greetd foot' ;;
    '') more= ;;
    esac
    dnf -qy upgrade
    dnf -qy install $base $more
    ;;
opensuse*)
    zypper -n --gpg-auto-import-keys refresh
    # The small kernel of the cloud images has no graphics drivers.
    zypper -n remove kernel-default-base || true
    zypper -n install kernel-default kernel-default-devel gcc make pciutils polkit tar gzip
    command -v pkexec || zypper -n install pkexec
    case $desktop in
    kde) zypper -n install -t pattern kde_plasma; zypper -n install sddm konsole ;;
    gnome) zypper -n install -t pattern gnome_basic; zypper -n install gdm ;;
    esac
    ;;
arch)
    pacman -Syu --noconfirm --needed linux linux-headers gcc make pciutils polkit
    case $desktop in
    kde) pacman -S --noconfirm --needed plasma-desktop plasma-workspace sddm konsole ttf-dejavu noto-fonts breeze-icons pipewire-jack qt6-multimedia-ffmpeg ;;
    gnome) pacman -S --noconfirm --needed gnome-shell gdm gnome-session gnome-control-center gnome-backgrounds noto-fonts pipewire-jack ;;
    hyprland) pacman -S --noconfirm --needed hyprland uwsm waybar greetd noto-fonts foot ;;
    esac
    ;;
esac

# Log the test user in without a password.
auto() { mkdir -p "$(dirname "$1")"; cat >"$1"; }
case $desktop in
gnome)
    for f in /etc/gdm/custom.conf /etc/gdm3/custom.conf /etc/gdm3/daemon.conf; do
        [ -d "$(dirname $f)" ] && printf '[daemon]\nAutomaticLoginEnable=True\nAutomaticLogin=tester\n' >$f
    done
    # No welcome dialog or screen lock in front of what is tested.
    mkdir -p /etc/dconf/profile /etc/dconf/db/local.d
    printf 'user-db:user\nsystem-db:local\n' >/etc/dconf/profile/user
    cat >/etc/dconf/db/local.d/00-test <<'EOF'
[org/gnome/shell]
welcome-dialog-last-shown-version='999'
[org/gnome/desktop/session]
idle-delay=uint32 0
[org/gnome/desktop/screensaver]
lock-enabled=false
EOF
    dconf update
    apt-get -qy purge gnome-initial-setup 2>/dev/null || true
    unit=gdm; [ -e /usr/lib/systemd/system/gdm3.service ] && unit=gdm3
    systemctl enable $unit || true
    ;;
kde)
    session=plasma; [ -e /usr/share/wayland-sessions/plasmawayland.desktop ] && session=plasmawayland
    printf '[Autologin]\nUser=tester\nSession=%s\n' $session | auto /etc/sddm.conf.d/test.conf
    for d in gdm plasmalogin display-manager-legacy display-manager; do systemctl disable $d 2>/dev/null || true; done
    systemctl enable --force sddm
    ;;
xfce | cinnamon | mate | lxqt)
    session=$desktop
    printf '[Seat:*]\nautologin-user=tester\nautologin-user-timeout=0\nuser-session=%s\nautologin-session=%s\n' \
        $session $session | auto /etc/lightdm/lightdm.conf.d/test.conf
    ;;
cosmic | sway | hyprland)
    case $desktop in
    cosmic) start=start-cosmic ;;
    sway) start=sway ;;
    hyprland) start='uwsm start hyprland.desktop' ;;
    esac
    printf '[terminal]\nvt = 1\n[default_session]\ncommand = "agreety --cmd /bin/sh"\nuser = "tester"\n[initial_session]\ncommand = "%s"\nuser = "tester"\n' "$start" |
        auto /etc/greetd/config.toml
    systemctl disable cosmic-greeter 2>/dev/null || true
    systemctl enable --force greetd
    ;;
esac
[ -z "$desktop" ] || systemctl set-default graphical.target
for group in video render; do getent group $group >/dev/null && usermod -aG $group tester; done
systemctl enable sshd 2>/dev/null || true
