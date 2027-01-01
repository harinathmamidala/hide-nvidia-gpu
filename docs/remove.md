# Taking the GPU off the PCI bus: `hide --remove`

Most people do not need this. It makes the GPU disappear completely, also from `lspci`
and from the desktop. Use it if your GPU cannot sleep while the desktop has it open
(`hide` tells you), or if your system has no systemd. It is stricter and riskier, may
need the setup below, and has [not been tested on real hardware yet](testing.md).

It removes every function of the card through
`/sys/bus/pci/devices/<address>/remove`. `restore` wakes the PCIe port, waits for the
link, rescans the bus below it, waits for the driver, puts the power settings back,
and opens `/dev/nvidia0` to prove that the GPU really starts. By hand, this has two
traps:

**Removing a GPU that is in use hangs.** NVIDIA's driver does not refuse. It waits
inside the kernel, with no timeout, until every user has closed the GPU, and blocks
PCI rescans meanwhile ([`nv_pci_remove_helper`][nvpci]). Open `/dev/i2c-*` nodes of
the GPU cause the same hang. So hidedgpu looks through the open files and memory
mappings of every process, and refuses if anything would block. Desktops and sound
servers that hold only `/dev/dri` or `/dev/snd` nodes are first told that the device
is gone, which makes them let go; if they do not, hidedgpu takes it back.

**Rescanning can find nothing.** With nothing behind it, the PCIe port goes to sleep.
The kernel does not wake it for a scoped rescan, and skips its usual wait for the
link because there is no device to wait for ([`pci.c`][pcic]). hidedgpu does both,
and retries.

## Setup

`hidedgpu check --remove` tells you whether you need any of this.

### KDE Plasma

Since version 6.7, KWin loads every installed Vulkan and OpenGL driver. NVIDIA's keep
`/dev/nvidia0` open until the process that loaded them ends, so KWin cannot let go of
the GPU. Limit KWin to Mesa, then log out and back in:

```sh
install -Dm 644 contrib/kwin-mesa-only.conf \
  ~/.config/systemd/user/plasma-kwin_wayland.service.d/hidedgpu.conf
```

Games and `prime-run` still use the NVIDIA GPU. Monitors connected to ports of the
NVIDIA GPU may become slower or stop working.

### GNOME

Tell GNOME Shell to ignore the GPU, then reboot. Monitors on the NVIDIA GPU's ports
stay dark.

```sh
sudo install -m 644 contrib/61-mutter-ignore-nvidia.rules /etc/udev/rules.d/
```

### X11 sessions

Xorg opens every GPU when it starts and cannot release NVIDIA's. Use a Wayland
session, or start Xorg without the GPU (`Option "AutoAddGPU" "false"` in a
`ServerFlags` section), which also disables render offloading in that session.

## Limitations

- **Driver 580.119 or later** is needed if `nvidia_drm` is loaded, as it is on nearly
  every desktop. Older versions (580.95 and before) never release the GPU while that
  module is loaded. hidedgpu detects this and refuses.
- **Every program that uses the GPU must be closed**, even one that only loaded
  NVIDIA's Vulkan driver to list GPUs, as many GTK 4 programs do.
- **Power saving depends on the laptop.** With no driver attached, only the PCIe port
  can switch the card off. hidedgpu reports whether it did. If it did not, the card
  may use *more* power than before, so restore it.
- It is refused when a monitor is connected to the NVIDIA GPU, sound plays through it,
  or a USB device hangs on its USB-C port.
- Some firmware brings the GPU back after suspend or on a charger change. The status
  then says "available".

[nvpci]: https://github.com/NVIDIA/open-gpu-kernel-modules/blob/620.85.02/kernel-open/nvidia/nv-pci.c
[pcic]: https://github.com/torvalds/linux/blob/master/drivers/pci/pci.c
