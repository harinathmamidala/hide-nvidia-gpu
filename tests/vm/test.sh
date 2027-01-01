#!/bin/bash
# Runs as the test user in the virtual machine. Everything here goes through the
# installed programs, pkexec and the real kernel.
GPU=10000:01:00.0
SYS=/sys/bus/pci/devices/$GPU
HELPER=/usr/local/libexec/hidedgpu-helper
failed=0 passed=0

ok() { passed=$((passed + 1)); echo "  ok    $1"; }
bad() { failed=$((failed + 1)); echo "  FAIL  $1"; }
check() { local what=$1; shift; if "$@" >/tmp/out 2>&1; then ok "$what"; else bad "$what: $(tail -4 /tmp/out | tr '\n' ' ')"; fi; }
refuses() { local what=$1; shift; if "$@" >/tmp/out 2>&1; then bad "$what"; else ok "$what"; fi; }
code() { local what=$1 want=$2; shift 2; "$@" >/tmp/out 2>&1; local got=$?; if [ $got = "$want" ]; then ok "$what"; else bad "$what: exit $got instead of $want: $(tail -4 /tmp/out | tr '\n' ' ')"; fi; }
opens() { sh -c ": <>$1"; }
denied() { sh -c ": <>$1" 2>&1 | grep -q 'not permitted'; }
asleep() { for _ in $(seq 50); do [ "$(cat $SYS/power_state)" = D3cold ] && return; sleep 0.2; done; return 1; }
awake_ms() { cat $SYS/power/runtime_active_time; }
# Reads whatever this user may read about the GPU, its audio and its port.
read_everything() {
    find $SYS/ ${SYS%0}1/ /sys/bus/pci/devices/10000:00:01.0/ /proc/driver/nvidia -type f -readable \
        -not -path '*/10000:01:*/10000:01:*' -exec timeout 5 head -c 256 {} + >/dev/null 2>&1
    lspci -vvv >/dev/null 2>&1
}
# One by one, because the imitation GPU falls asleep again quickly.
name_waking_files() {
    local file before
    for file in $(find $SYS/ ${SYS%0}1/ /sys/bus/pci/devices/10000:00:01.0/ /proc/driver/nvidia -type f -readable \
        -not -path '*/10000:01:*/10000:01:*' -not -path '*:00:01.0/10000:01:*' 2>/dev/null) lspci 'lspci -v' 'lspci -vvv'; do
        asleep || return
        before=$(awake_ms)
        case $file in /*) head -c 256 "$file" >/dev/null 2>&1 ;; *) $file >/dev/null 2>&1 ;; esac
        sleep 0.02
        [ "$(awake_ms)" = "$before" ] || echo "        wakes it: $file"
    done
}
state_is() { [ "$(hidedgpu --json | sed 's/.*"class":"\([a-z]*\)".*/\1/')" = "$1" ]; }
modes() { stat -Lc '%a %n' $SYS/{config,current_link_speed,current_link_width,max_link_speed,max_link_width} \
    /sys/bus/pci/devices/10000:00:01.0/{config,secondary_bus_number} /proc/bus/pci/10000:01/00.0; }
render() { echo /dev/dri/$(ls $SYS/drm | grep render); }
finish() { echo "$passed passed, $failed failed"; [ $failed = 0 ]; exit; }

. /etc/os-release
echo "## $PRETTY_NAME, kernel $(uname -r), $(systemctl --version | head -1)"

if [ "${1:-}" = after-suspend ]; then
    check 'it stays hidden after suspend and resume' denied /dev/nvidia0
    refuses 'and the files that wake it stay protected' cat $SYS/config
    code 'restore' 0 hidedgpu restore
    check 'applications can open it again' opens /dev/nvidia0
    finish
fi
if [ "${1:-}" = after-reboot ]; then
    check 'a reboot makes the GPU available again' state_is available
    check 'applications can open it again' opens /dev/nvidia0
    finish
fi

before=$(modes)
nodes="/dev/nvidia0 /dev/nvidiactl /dev/nvidia-modeset /dev/nvidia-uvm $(render)"
check 'the GPU is available at first' state_is available
for n in $nodes; do check "an application can open $n" opens $n; done
check 'check says that it can be hidden' hidedgpu check

echo 'In use:'
sleep 300 3<>/dev/nvidia0 & holder=$!
sleep 0.3
code 'hide asks to close the program first' 6 hidedgpu hide
cp /tmp/out /tmp/in-use
check 'and names it' grep "sleep (pid $holder)" /tmp/in-use
check 'and changes nothing' opens /dev/nvidia0
code 'hide --force hides it anyway' 0 hidedgpu hide --force
check 'new programs cannot open it' denied /dev/nvidia0
code 'restore' 0 hidedgpu restore
kill $holder

echo 'Hidden:'
code 'hide' 0 hidedgpu hide
check 'the status says hidden' state_is hidden
for n in $nodes; do check "an application cannot open $n" denied $n; done
check 'nor can root in a user session' sudo sh -c "sh -c ': <>/dev/nvidia0' 2>&1 | grep -q 'not permitted'"
check 'nor can a service of the user' sh -c "systemd-run --user --wait --pipe -q sh -c ': <>/dev/nvidia0' 2>&1 | grep -q 'not permitted'"
check 'system services still can' sudo systemd-run --wait -q sh -c ': <>/dev/nvidia0'
other=$(for d in /dev/dri/renderD*; do [ $d = $(render) ] || echo $d; done | head -1)
[ -z "$other" ] || check "the other GPU ($other) still works" opens $other
refuses 'applications cannot read files that wake the GPU' cat $SYS/config
refuses 'nor the older interface to them' cat /proc/bus/pci/10000:01/00.0
check 'root can' sudo cat $SYS/config
if [ "$VERSION_ID" = 22.04 ]; then
    # Its lspci leaves out devices whose configuration it cannot read.
    check 'lspci still lists the other devices' sh -c 'lspci 2>/dev/null | grep -qi virtio'
else
    check 'lspci still lists the GPU' sh -c 'lspci -D 2>/dev/null | grep -qi "10000:01:00.0.*nvidia"'
fi
if [ -e $SYS/power_state ]; then
    check 'the GPU falls asleep' asleep
    awake=$(awake_ms)
    read_everything
    sleep 0.5
    if [ "$(awake_ms)" = "$awake" ]; then
        ok 'reading everything about it does not wake it'
    else
        bad 'reading everything about it does not wake it'
        name_waking_files
    fi
    sudo head -c 64 $SYS/config >/dev/null
    check '(which this test would notice)' [ "$(awake_ms)" != "$awake" ]
fi
code 'hiding it again is harmless' 0 hidedgpu hide
sudo systemctl daemon-reload && sudo systemctl daemon-reexec && systemctl --user daemon-reload
check 'it stays hidden when systemd reloads' denied /dev/nvidia0
code 'restore' 0 hidedgpu restore
check 'the status says available' state_is available
for n in $nodes; do check "an application can open $n" opens $n; done
check 'all file permissions are as before' [ "$(modes)" = "$before" ]
code 'restoring it again is harmless' 0 hidedgpu restore

echo 'Stress:'
cycles=0
for _ in $(seq 15); do
    hidedgpu hide >/dev/null 2>&1 && denied /dev/nvidia0 && hidedgpu restore >/dev/null 2>&1 && opens /dev/nvidia0 && cycles=$((cycles + 1))
done
check "15 cycles of hide and restore ($cycles worked)" [ $cycles = 15 ]
clean=0
for ms in 001 003 005 008 012 016 020 025 030 040 050 070 100 150 200; do
    sudo timeout -s KILL 0.$ms $HELPER hide >/dev/null 2>&1
    sleep 0.1
    hidedgpu restore >/dev/null 2>&1 && state_is available && opens /dev/nvidia0 && [ "$(modes)" = "$before" ] && clean=$((clean + 1))
done
check "restore cleans up after the helper was killed ($clean of 15)" [ $clean = 15 ]
for _ in 1 2 3 4 5 6; do sudo $HELPER hide & sudo $HELPER restore & done >/dev/null 2>&1
wait
hidedgpu restore >/dev/null 2>&1
check 'parallel operations leave a consistent state' sh -c "hidedgpu | grep -q ': available'"
check 'and the permissions as before' [ "$(modes)" = "$before" ]

echo 'Off the PCI bus:'
cycles=0 node=$(render)
for _ in 1 2 3; do
    hidedgpu hide --remove >/tmp/remove 2>&1 && state_is hidden && [ ! -e $SYS ] && [ ! -e "$node" ] &&
        hidedgpu restore >/tmp/restore 2>&1 && state_is available && opens /dev/nvidia0 && [ -e "$node" ] && cycles=$((cycles + 1))
done
check "3 cycles of hide --remove and restore ($cycles worked; $(tail -1 /tmp/remove) $(tail -1 /tmp/restore 2>&1))" [ $cycles = 3 ]
sleep 300 3<>/dev/nvidia0 & holder=$!
sleep 0.3
code 'hide --remove refuses while a program uses the GPU' 2 hidedgpu hide --remove
kill $holder

echo 'Kernel log and uninstalling:'
if sudo dmesg | grep -E 'BUG:|Oops|general protection|WARNING: .*(bpf|cgroup|pci)' >/tmp/kernel; then bad "kernel errors: $(head -3 /tmp/kernel)"; else ok 'no kernel errors'; fi
hidedgpu hide >/dev/null 2>&1
check 'uninstalling works while the GPU is hidden' sudo sh -c "cd $HOME/hidedgpu-*/ && ./uninstall.sh"
check 'and brings the GPU back' opens /dev/nvidia0
check 'and removes everything' [ -z "$(find /usr/local /usr/share/polkit-1 /usr/lib/tmpfiles.d /run/hidedgpu -name '*hidedgpu*' 2>/dev/null)" ]
(cd ~/hidedgpu-*/ && sudo ./install.sh >/dev/null)
finish
