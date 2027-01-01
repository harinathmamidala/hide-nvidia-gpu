# Part of run.sh: what can only be tested with a real desktop session. Uses
# guest() and screen(), and leaves screenshots in $out.
shots=0
shot() { shots=$((shots + 1)); screen shot "$out/$(printf %02d $shots)-$1.png"; }
phase() { guest "bash vm/desktop-test.sh $desktop $*"; }

test_desktop() {
    local bad=0
    phase wait || { shot no-desktop; return 1; }
    shot desktop
    phase session || bad=1
    phase setup || bad=1
    sleep 4
    shot available
    if [ "$desktop" = gnome ]; then
        screen key esc; sleep 1; screen key meta_l-s; sleep 2
        shot quick-settings
    fi
    phase tray-start || bad=1
    sleep 4
    shot tray
    phase tray-check || bad=1
    guest 'hidedgpu hide'; sleep 4
    shot hidden
    guest 'hidedgpu restore'
    phase end || bad=1
    return $bad
}
