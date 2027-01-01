#!/bin/bash
# Boots a distribution in a virtual machine with an imitation NVIDIA GPU and
# tests a release archive in it.
#   tests/vm/run.sh ARCHIVE DISTRIBUTION [DESKTOP]
# Needs qemu-system-x86_64, cloud-localds and /dev/kvm. Results: vm-results/
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
archive=$(realpath "$1") distro=$2 desktop=${3:-}
out=$PWD/vm-results/$distro${desktop:+-$desktop}
work=${VM_WORK:-$PWD/vm-work}/$distro${desktop:+-$desktop}
mkdir -p "$out" "$work"

fedora=https://download.fedoraproject.org/pub/fedora/linux/releases
case $distro in
ubuntu-*) v=${distro#ubuntu-}; url=https://cloud-images.ubuntu.com/releases/$v/release/ubuntu-$v-server-cloudimg-amd64.img ;;
debian-12) url=https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-generic-amd64.qcow2 ;;
debian-13) url=https://cloud.debian.org/images/cloud/trixie/latest/debian-13-generic-amd64.qcow2 ;;
fedora-43) url=$fedora/43/Cloud/x86_64/images/Fedora-Cloud-Base-Generic-43-1.6.x86_64.qcow2 ;;
fedora-44) url=$fedora/44/Cloud/x86_64/images/Fedora-Cloud-Base-Generic-44-1.7.x86_64.qcow2 ;;
opensuse-tumbleweed) url=https://download.opensuse.org/tumbleweed/appliances/openSUSE-Tumbleweed-Minimal-VM.x86_64-Cloud.qcow2 ;;
opensuse-leap-16) url=https://download.opensuse.org/distribution/leap/16.0/appliances/Leap-16.0-Minimal-VM.x86_64-Cloud.qcow2 ;;
arch) url=https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2 ;;
*) echo "unknown distribution: $distro" >&2; exit 2 ;;
esac

display=virtio-vga,xres=1280,yres=800
# On this kernel, virtio's graphics device is not a direct child of the PCI
# device, as it is for real GPUs.
[ "$distro" != ubuntu-22.04 ] || display=VGA

step() { echo "::group::$*"; }
end() { echo '::endgroup::'; }

step "Start $distro"
curl -fsSL --retry 4 --retry-delay 5 -o "$work/base.img" "$url"
qemu-img create -q -f qcow2 -F qcow2 -b "$work/base.img" "$work/disk.qcow2" 24G
ssh-keygen -q -t ed25519 -N '' -f "$work/key" <<<y >/dev/null
cat >"$work/user-data" <<EOF
#cloud-config
hostname: $distro
users:
  - name: tester
    gecos: Tester
    shell: /bin/bash
    lock_passwd: false
    plain_text_passwd: tester
    sudo: 'ALL=(ALL) NOPASSWD:ALL'
    ssh_authorized_keys: ['$(cat "$work/key.pub")']
growpart: { mode: auto, devices: ['/'] }
EOF
echo "instance-id: $distro" >"$work/meta-data"
cloud-localds "$work/seed.iso" "$work/user-data" "$work/meta-data"
qemu-system-x86_64 -enable-kvm -cpu host -smp "$(nproc)" -m "${VM_MEMORY:-4096}" \
    -drive file="$work/disk.qcow2",if=virtio,cache=unsafe -drive file="$work/seed.iso",if=virtio,format=raw \
    -nic user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:2222-:22 \
    -device "$display" -device qemu-xhci -device usb-tablet -device usb-kbd \
    -display none -serial file:"$out/console.log" -qmp unix:"$work/qmp",server,nowait &
vm=$!
trap 'kill $vm 2>/dev/null || true' EXIT

ssh_options=(-q -i "$work/key" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 -o ServerAliveInterval=15)
guest() { ssh "${ssh_options[@]}" -p 2222 tester@127.0.0.1 "$@"; }
wait_for_guest() {
    for _ in $(seq 120); do
        kill -0 $vm 2>/dev/null || { echo 'the virtual machine stopped' >&2; exit 1; }
        guest true 2>/dev/null && return
        sleep 2
    done
    echo 'the virtual machine does not answer' >&2
    tail -40 "$out/console.log" >&2
    exit 1
}
boot_id() { guest cat /proc/sys/kernel/random/boot_id 2>/dev/null || true; }
restart_guest() {
    local before; before=$(boot_id)
    guest sudo systemctl reboot || true
    for _ in $(seq 60); do
        sleep 2
        local now; now=$(boot_id)
        [ -n "$now" ] && [ "$now" != "$before" ] && return
    done
    echo 'the virtual machine did not restart' >&2
    # What is it waiting for? (The kernel lists blocked tasks on the console.)
    screen shot "$out/stuck.png"
    screen key alt-sysrq-w
    sleep 2
    return 1
}
screen() { python3 "$here/qmp.py" "$work/qmp" "$@"; }
wait_for_guest
guest 'command -v cloud-init >/dev/null && sudo cloud-init status --wait >/dev/null' || true
end

step 'Install packages'
scp "${ssh_options[@]}" -P 2222 -r "$here" "$archive" tester@127.0.0.1: >/dev/null
# In the background, because installing a desktop may restart the network.
guest "sudo systemd-run -q --unit=prepare sh -c 'sh /home/tester/vm/prepare.sh $desktop >/var/log/prepare.log 2>&1; echo \$? >/var/log/prepare.code'"
code=
for _ in $(seq 240); do
    code=$(guest 'cat /var/log/prepare.code 2>/dev/null' || true)
    [ -n "$code" ] && break
    sleep 5
done
guest 'sudo cat /var/log/prepare.log' >"$out/prepare.log" || true
[ "$code" = 0 ] || { tail -60 "$out/prepare.log"; exit 1; }
restart_guest
end

step 'Install hidedgpu and the imitation GPU'
guest 'sh vm/setup.sh'
end

result=0
if [ -z "$desktop" ]; then
    guest 'bash vm/test.sh' 2>&1 | tee "$out/results.txt" || result=1
    guest 'hidedgpu hide'
    guest 'sudo sysctl -q kernel.sysrq=1'
    guest "sudo sh -c 'echo deep >/sys/power/mem_sleep; systemd-run -q --on-active=1 systemctl suspend'" || true
    sleep 12
    if screen wakeup 2>/dev/null && wait_for_guest; then
        guest 'bash vm/test.sh after-suspend' 2>&1 | tee -a "$out/results.txt" || result=1
    else
        echo '  note  this virtual machine cannot suspend' | tee -a "$out/results.txt"
        screen reset
        wait_for_guest
    fi
    if ! restart_guest; then
        echo '  note  after a suspend, this virtual machine cannot restart even if nothing is hidden' | tee -a "$out/results.txt"
        screen reset
        wait_for_guest
    fi
    # A reboot must always make the GPU available again.
    guest 'hidedgpu hide && hidedgpu'
    restart_guest
    guest 'bash vm/test.sh after-reboot' 2>&1 | tee -a "$out/results.txt" || result=1
else
    restart_guest
    # shellcheck source=tests/vm/desktop.sh
    . "$here/desktop.sh"
    test_desktop 2>&1 | tee "$out/results.txt" || result=1
fi
guest 'sudo journalctl -b --no-pager' >"$out/journal.txt" 2>/dev/null || true
guest 'sudo dmesg' >"$out/dmesg.txt" 2>/dev/null || true
exit $result
