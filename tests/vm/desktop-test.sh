#!/bin/bash
# Runs as the test user, next to a graphical session: desktop-test.sh DESKTOP PHASE
desktop=$1 phase=$2 # and arguments of the phase
export XDG_RUNTIME_DIR=/run/user/$(id -u)
export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
failed=0
ok() { echo "  ok    $1"; }
bad() { failed=1; echo "  FAIL  $1"; }
check() { local what=$1; shift; if "$@" >/tmp/out 2>&1; then ok "$what"; else bad "$what: $(tail -4 /tmp/out | tr '\n' ' ')"; fi; }
denied() { sh -c ": <>$1" 2>&1 | grep -q 'not permitted'; }
state_is() { [ "$(hidedgpu --json | sed 's/.*"class":"\([a-z]*\)".*/\1/')" = "$1" ]; }
# Runs something the way desktops start applications.
app() { systemd-run --user --collect --wait --pipe -q -- "$@"; }

case $desktop in
gnome) compositor=gnome-shell ;;
kde) compositor=kwin_wayland ;;
xfce) compositor=xfwm4 ;;
cinnamon) compositor=cinnamon ;;
mate) compositor=marco ;;
lxqt) compositor=lxqt-panel ;;
cosmic) compositor=cosmic-comp ;;
sway) compositor=sway ;;
hyprland) compositor=Hyprland ;;
esac
pid_of() { pgrep -u "$(id -u)" -x "$1" | head -1; }
# The program that draws the screen: on X11 that is the X server.
server() { pid_of $compositor; pgrep -x Xorg | head -1; }

case $phase in
wait)
    for _ in $(seq 90); do [ -n "$(pid_of $compositor)" ] && break; sleep 2; done
    sleep 20
    pid=$(pid_of $compositor)
    [ -n "$pid" ] || { echo "  FAIL  $compositor did not start"; loginctl; exit 1; }
    . /etc/os-release
    echo "## $desktop on $PRETTY_NAME: $($compositor --version 2>/dev/null | head -1), kernel $(uname -r)"
    ;;
session)
    server >/tmp/servers
    for p in $(cat /tmp/servers); do echo "  $(cat /proc/$p/comm) runs in $(sed -n 's/^0:://p' /proc/$p/cgroup)"; done
    check 'the GPU is available at first' state_is available
    check 'hide, started by an application' app hidedgpu hide
    check 'the status says hidden' state_is hidden
    check 'an application cannot open the GPU' sh -c "systemd-run --user --collect --wait --pipe -q sh -c ': <>/dev/nvidia0' 2>&1 | grep -q 'not permitted'"
    for p in $(cat /tmp/servers); do
        group=$(sed -n 's/^0:://p' /proc/$p/cgroup) name=$(cat /proc/$p/comm)
        if sudo sh -c "echo \$\$ >'/sys/fs/cgroup$group/cgroup.procs' && : <>/dev/nvidia0" 2>/dev/null; then
            ok "$name can still open it"
        else
            echo "  note  $name keeps only what it has open"
        fi
    done
    for _ in 1 2 3 4 5; do hidedgpu restore && app hidedgpu hide; done >/dev/null 2>&1
    check 'still hidden after 5 more cycles' state_is hidden
    check 'restore, started by an application' app hidedgpu restore
    check 'an application can open the GPU again' app sh -c ': <>/dev/nvidia0'
    server >/tmp/servers-now
    check 'the desktop was not disturbed' cmp /tmp/servers /tmp/servers-now
    ;;
setup)
    case $desktop in
    gnome)
        check 'GNOME knows the extension' gnome-extensions info hidedgpu@hidedgpu.github.io
        gnome-extensions enable hidedgpu@hidedgpu.github.io
        sleep 3
        check 'GNOME runs the extension' sh -c "gnome-extensions info hidedgpu@hidedgpu.github.io | grep -Eq 'State: (ACTIVE|ENABLED)'"
        gnome-extensions info hidedgpu@hidedgpu.github.io | grep -iE 'state|error'
        journalctl --user -b --no-pager | grep -i hidedgpu | grep -iE 'error|warn' | head -5
        ;;
    kde)
        check 'Plasma knows the applet' sh -c "kpackagetool6 --type Plasma/Applet --list --global 2>/dev/null | grep -q io.github.hidedgpu || ls /usr/local/share/plasma/plasmoids/io.github.hidedgpu"
        journalctl --user -b --no-pager | grep -i hidedgpu | grep -iE 'error|qml' | head -5
        ;;
    xfce)
        eval "$(systemctl --user show-environment | grep -E '^(DISPLAY|XAUTHORITY)=' | sed 's/^/export /')"
        export DISPLAY=${DISPLAY:-:0} XAUTHORITY=${XAUTHORITY:-$HOME/.Xauthority}
        ids=$(xfconf-query -c xfce4-panel -p /panels/panel-1/plugin-ids | grep -E '^[0-9]+$')
        set --; for i in $ids 99; do set -- "$@" -t int -s $i; done
        xfconf-query -c xfce4-panel -p /plugins/plugin-99 -n -t string -s genmon
        xfconf-query -c xfce4-panel -p /plugins/plugin-99/command -n -t string -s '/usr/local/bin/hidedgpu status --genmon'
        xfconf-query -c xfce4-panel -p /plugins/plugin-99/use-label -n -t bool -s false
        xfconf-query -c xfce4-panel -p /plugins/plugin-99/update-period -n -t int -s 1000
        mkdir -p ~/.config/xfce4/panel
        printf 'Command=/usr/local/bin/hidedgpu status --genmon\nUseLabel=0\nText=\nUpdatePeriod=1000\n' >~/.config/xfce4/panel/genmon-99.rc
        check 'the panel accepts the Generic Monitor' xfconf-query -c xfce4-panel -p /panels/panel-1/plugin-ids -a "$@"
        xfce4-panel -r >/dev/null 2>&1 &
        ;;
    sway | hyprland)
        mkdir -p ~/.config/waybar
        cat >~/.config/waybar/config <<'EOF'
{ "layer": "top", "modules-left": ["clock"], "modules-right": ["custom/gpu", "tray"],
  "custom/gpu": { "exec": "hidedgpu status --json", "return-type": "json", "format": "GPU {alt}", "interval": 2, "on-click": "hidedgpu toggle --notify" } }
EOF
        for v in $(systemctl --user show-environment | grep -E '^(WAYLAND_DISPLAY|SWAYSOCK)='); do export "$v"; done
        export WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-wayland-1}
        pgrep -x waybar >/dev/null && pkill -x waybar
        setsid waybar >/tmp/waybar.log 2>&1 &
        sleep 4
        check 'Waybar runs with the module' pgrep -x waybar
        ;;
    esac
    ;;
expect)
    check "$4" state_is "$3"
    ;;
demo-start)
    cp "$(command -v sleep)" /tmp/demo-game
    systemd-run --user --collect -q --unit=demo-game sh -c 'exec /tmp/demo-game 600 3<>/dev/nvidia0'
    sleep 1
    ;;
demo-stop)
    systemctl --user stop demo-game
    ;;
relogin)
    # Logging in while the GPU is hidden must give a working desktop.
    sudo rm -f /run/gdm*/ran-once /run/greetd*.run
    sudo systemctl restart display-manager
    sleep 8
    for _ in $(seq 45); do [ -n "$(pid_of $compositor)" ] && break; sleep 2; done
    sleep 15
    check 'the desktop starts while the GPU is hidden' pgrep -u "$(id -u)" -x $compositor
    check 'and the GPU is still hidden' state_is hidden
    check 'restore in the new session' app hidedgpu restore
    server >/tmp/servers
    ;;
tray-start)
    setsid hidedgpu tray >/tmp/tray.log 2>&1 &
    echo $! >/tmp/tray.pid
    ;;
tray-check)
    items=$(busctl --user get-property org.kde.StatusNotifierWatcher /StatusNotifierWatcher org.kde.StatusNotifierWatcher RegisteredStatusNotifierItems 2>&1)
    echo "  tray items: $items"
    if pgrep -x hidedgpu >/dev/null && busctl --user --no-pager list | grep -q 'StatusNotifierItem-.*hidedgpu'; then
        ok 'the temporary tray icon is registered'
    else
        echo "  note  no temporary tray icon here: $(tail -2 /tmp/tray.log | tr '\n' ' ')"
    fi
    pkill -x hidedgpu
    true
    ;;
end)
    server >/tmp/servers-now
    check 'the desktop still runs undisturbed' cmp /tmp/servers /tmp/servers-now
    check 'the GPU is available at the end' state_is available
    ;;
esac
exit $failed
