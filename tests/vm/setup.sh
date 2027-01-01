#!/bin/sh
# Runs as the test user: installs the archive, and the imitation GPU so that it
# is there before any desktop starts.
set -eu
cd ~
tar xzf hidedgpu-*.tar.gz
(cd hidedgpu-*/ && sudo ./install.sh)
# Nobody is there to type a password.
sudo tee /etc/polkit-1/rules.d/49-test.rules >/dev/null <<'EOF'
polkit.addRule(function (action, subject) {
    if (action.id == "io.github.hidedgpu.manage" && subject.user == "tester") return polkit.Result.YES;
});
EOF
cp -r vm/fakegpu /tmp/fakegpu
make -C /tmp/fakegpu >/tmp/fakegpu.log 2>&1 || { tail -30 /tmp/fakegpu.log; exit 1; }
sudo mkdir -p /opt/fakegpu
sudo cp /tmp/fakegpu/nvidia.ko /opt/fakegpu/
sudo tee /opt/fakegpu/load.sh >/dev/null <<'EOF'
#!/bin/sh
set -e
modprobe drm
insmod /opt/fakegpu/nvidia.ko
uvm=$(awk '$2 == "nvidia-uvm" { print $1 }' /proc/devices)
for node in "nvidia0 195 0" "nvidia-modeset 195 254" "nvidiactl 195 255" "nvidia-uvm $uvm 0"; do
    set -- $node
    rm -f /dev/$1
    mknod -m 666 /dev/$1 c $2 $3
done
udevadm settle
EOF
sudo tee /etc/systemd/system/fakegpu.service >/dev/null <<'EOF'
[Unit]
Description=Imitation NVIDIA GPU
Before=display-manager.service greetd.service graphical.target sshd.service ssh.service
After=systemd-udevd.service
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/sh /opt/fakegpu/load.sh
[Install]
WantedBy=multi-user.target
EOF
sudo systemctl daemon-reload
sudo systemctl enable --now fakegpu.service
lspci -D | grep -i nvidia
ls -l /dev/nvidia* /dev/dri
hidedgpu
