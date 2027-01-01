#!/bin/sh
# Runs as the test user: installs the archive, and the imitation GPU so that it
# is there before any desktop starts.
set -eu
cd ~
tar xzf hidedgpu-*.tar.gz
(cd hidedgpu-*/ && sudo ./install.sh)
# Nobody is there to type a password.
if sudo test -d /etc/polkit-1/localauthority && ! sudo test -d /etc/polkit-1/rules.d; then
    printf '[test]\nIdentity=unix-user:tester\nAction=io.github.hidedgpu.manage\nResultAny=yes\nResultInactive=yes\nResultActive=yes\n' |
        sudo tee /etc/polkit-1/localauthority/50-local.d/test.pkla >/dev/null
fi
sudo mkdir -p /etc/polkit-1/rules.d
sudo tee /etc/polkit-1/rules.d/49-test.rules >/dev/null <<'EOF'
polkit.addRule(function (action, subject) {
    if (action.id == "io.github.hidedgpu.manage" && subject.user == "tester") return polkit.Result.YES;
});
EOF
cp -r vm/fakegpu /tmp/fakegpu
make -C /tmp/fakegpu >/tmp/fakegpu.log 2>&1 || { tail -30 /tmp/fakegpu.log; exit 1; }
# Where SELinux expects modules and programs.
module=/lib/modules/$(uname -r)/extra/nvidia.ko
sudo install -Dm 644 /tmp/fakegpu/nvidia.ko "$module"
sudo tee /usr/local/libexec/fakegpu >/dev/null <<'EOF'
#!/bin/sh
set -ex
modprobe drm
insmod /lib/modules/$(uname -r)/extra/nvidia.ko
uvm=$(awk '$2 == "nvidia-uvm" { print $1 }' /proc/devices)
for node in "nvidia0 195 0" "nvidia-modeset 195 254" "nvidiactl 195 255" "nvidia-uvm $uvm 0"; do
    set -- $node
    rm -f /dev/$1
    mknod -m 666 /dev/$1 c $2 $3
done
if command -v restorecon; then restorecon /dev/nvidia*; fi
udevadm settle
EOF
sudo chmod 755 /usr/local/libexec/fakegpu
if command -v restorecon >/dev/null; then sudo restorecon -R "$(dirname "$module")" /usr/local/libexec; fi
sudo tee /etc/systemd/system/fakegpu.service >/dev/null <<'EOF'
[Unit]
Description=Imitation NVIDIA GPU
Before=display-manager.service greetd.service graphical.target sshd.service ssh.service
After=systemd-udevd.service
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/libexec/fakegpu
[Install]
WantedBy=multi-user.target
EOF
sudo systemctl daemon-reload
sudo systemctl enable --now fakegpu.service || {
    sudo journalctl -b --no-pager -u fakegpu.service
    sudo journalctl -b --no-pager | grep -iE 'avc|module|nvidia' | tail -20
    exit 1
}
lspci -D | grep -i nvidia
ls -l /dev/nvidia* /dev/dri
hidedgpu
