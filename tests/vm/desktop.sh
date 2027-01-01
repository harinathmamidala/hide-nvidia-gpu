# Part of run.sh: what can only be tested with a real desktop session. Uses
# guest() and screen(), and leaves screenshots in $out.
shots=0
shot() { shots=$((shots + 1)); screen shot "$out/$(printf %02d $shots)-$1.png"; }
phase() { guest "bash vm/desktop-test.sh $desktop $(printf '%q ' "$@")" || bad=1; }

# Uses the applet with the mouse, as a person would.
use_plasma_applet() {
    # Opening it again clears the last message, which moves the button.
    reopen() { screen key esc; sleep 2; screen click 1101 768; sleep 3; }
    reopen
    shot popup-available
    phase demo-start
    screen click "$1" "$2"; sleep 4
    shot popup-in-use
    phase expect available 'the applet does not hide a GPU that is in use'
    screen click "$3" "$4"; sleep 14
    phase expect hidden 'clicking "Hide Anyway" hides it'
    guest 'hidedgpu restore'
    phase demo-stop
    reopen
    screen click "$1" "$2"; sleep 14
    shot popup-hidden
    phase expect hidden 'clicking "Hide GPU" hides it'
    reopen
    screen click "$1" "$2"; sleep 5
    shot popup-restored
    phase expect available 'clicking "Restore GPU" restores it'
    screen key esc
}
use_gnome_toggle() {
    screen key esc; sleep 1; screen key meta_l-s; sleep 2
    shot quick-settings-available
    phase demo-start
    screen click "$1" "$2"; sleep 3
    shot quick-settings-in-use
    phase expect available 'the toggle does not hide a GPU that is in use'
    screen key esc; sleep 2
    shot notification-in-use
    screen click 640 170; sleep 14
    shot notification-hide-anyway
    phase expect hidden 'clicking "Hide Anyway" hides it'
    guest 'hidedgpu restore'
    phase demo-stop
    screen key meta_l-s; sleep 2
    screen click "$1" "$2"; sleep 14
    shot quick-settings-hidden
    phase expect hidden 'clicking the toggle hides the GPU'
    screen click "$1" "$2"; sleep 5
    phase expect available 'clicking it again restores the GPU'
    screen key esc
}

test_desktop() {
    local bad=0
    phase wait
    [ $bad = 0 ] || { shot no-desktop; return 1; }
    shot desktop
    phase session
    phase setup
    sleep 4
    shot available
    case $distro-$desktop in
    arch-kde) use_plasma_applet 885 418 965 462 ;;
    arch-gnome) use_gnome_toggle 978 230 ;;
    esac
    phase tray-start
    sleep 4
    shot tray
    phase tray-check
    guest 'hidedgpu hide'; sleep 4
    shot hidden
    phase relogin
    sleep 4
    shot new-session
    phase end
    return $bad
}
