# hidedgpu

Hides an NVIDIA laptop GPU from applications, and brings it back, without rebooting,
unloading kernel modules or touching the driver installation.

```
$ hidedgpu
NVIDIA GeForce GTX 1650: available (0000:01:00.0)
Ready to use; power state D3cold.
$ hidedgpu hide
$ hidedgpu restore
```

While hidden, applications cannot open the GPU, so they see only the other one and
cannot wake it. The desktop (KWin, GNOME Shell) keeps it open, which does not stop
it from sleeping. A reboot always makes it available again.

`hide` first looks for applications that are using the GPU and asks you to close
them. `hide --force` skips that; those programs then keep the GPU until they exit.

## Test status

Read this before relying on it.

| What | How it was tested |
|---|---|
| Hide and restore logic, including failures, rollback and crash recovery | 33 automated tests against a simulated system |
| The kernel filter | In a small interpreter in the tests, and accepted by kernel 7.4 |
| **`hide` and `restore` on a real GPU** | Once, on a GTX 1650 with driver 620.85.02, Plasma 6.8.4 (Wayland), CachyOS. Hidden for ten minutes, then usable again. Info Center was denied the GPU and saw only the Intel one. The GPU was asleep (D3cold) right after hiding. It woke once while information tools were open, which led to the next row |
| That information tools do not wake the hidden GPU | With the same files made unreadable in a sandbox: `inxi -v8`, `lspci -vvv`, `fastfetch`, Mission Center, `nvtop`, `btop`, Info Center, `glxinfo`, `eglinfo`, `vulkaninfo` and `nvidia-smi` all left it in D3cold. **Not yet with a real `hide`** |
| That the GPU sleeps while KWin has it open | Measured on a GTX 1650 with driver 620.85.02: D3cold in 20 of 20 samples |
| That programs cope with being denied | Vulkan, EGL and `nvidia-smi`, with the same nodes denied through Landlock |
| Status, tray icon, Plasma applet loading, installer dry run | On CachyOS, kernel 7.4, Plasma 6.8.4 (Wayland) |
| **`hide --remove` on a real GPU** | **Not yet** |
| GNOME extension, `contrib/` files, other desktops and distributions | Not yet; written from documentation and source code |

## How it works

`hide` attaches a small filter to the cgroup `/user.slice`, which contains
everything that users run. The kernel consults it whenever a process opens a device
node, and it answers "not permitted" for the GPU's nodes: `/dev/nvidia*`, and its
own `/dev/dri` and `/dev/i2c` entries. The compositor's cgroup is exempt. systemd's
`DeviceAllow=` and container device rules use the same kernel feature.

- The filter needs no running process. It stays until `restore` detaches it or the
  computer restarts.
- It applies to root and setuid programs in the session, so NVIDIA's
  `nvidia-modprobe` cannot undo it as it undoes changed file permissions.
- Nothing is unloaded, unbound or removed, so nothing can hang.
- After attaching it, hidedgpu checks that the kernel now denies the GPU to hidedgpu
  itself, and that no application got in at the last moment.

Applications can still *read about* the GPU: `lspci`, `/sys` and hardware information
tools list it by name. A few of those files power the GPU up for about 20 seconds when
they are read: its PCI configuration, link speed and width, and the registers of its
HDMI audio, also those of the PCIe port above it. While the GPU is hidden, `hide` makes
these readable only by root, and `restore` puts the original permissions back. Tools
then leave out such details as the link speed, and `lspci` prints "Cannot open" for
them. Programs that run as root, such as `sudo lspci`, can still wake the GPU.

### Taking it off the bus instead: `hide --remove`

This makes the GPU disappear completely, also from `lspci` and from the desktop. Use
it if your GPU cannot sleep while the desktop has it open (`hide` tells you), or if
your system has no systemd. It is stricter and riskier, and may need the setup
[below](#setup-for-hide---remove).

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

### Why not something simpler

| Mechanism | Problem |
|---|---|
| Changing permissions on `/dev/nvidia*` | Does not apply to root, and NVIDIA's setuid `nvidia-modprobe` resets them |
| Environment variables that select the other GPU | Every program is free to ignore them |
| Only unbinding the driver | Hangs like removal does. NVIDIA's udev rule also sets `power/control=on` on unbind, which keeps the GPU powered |
| `vfio-pci` | Needs the same unbinding |

### What can go wrong

| Result | Exit code | Meaning |
|---|---|---|
| In use | 6 | Applications are using the GPU. Nothing was changed. The message names them |
| Refused | 2 | Nothing was changed. The message says why |
| Rolled back | 3 | It did not work, and the GPU is available as before |
| Waiting | 4 | Only with `--remove`: a program opened the GPU in the last few milliseconds. The kernel finishes once it is closed; then run `hidedgpu restore` |
| Failed | 5 | The GPU is not in the requested state. Running `hidedgpu restore` again is safe |

The state comes from the kernel. `/run/hidedgpu/state` records what to put back, and
restore works without it. Ctrl-C does not interrupt an operation. Everything is
logged: `journalctl -t hidedgpu`.

## Tray icon

**A permanent tray icon and "no running process" exclude each other on Linux.** In
the StatusNotifierItem protocol used by KDE, Xfce, GNOME's AppIndicator extension
and others, an icon is an object that a running program offers over D-Bus. In the
older X11 protocol, it is a window of a running program. When the program exits,
the icon disappears. No launcher or file format gets around this.

The way out is to let the desktop's own panel, which runs anyway, show the icon:

| Desktop | Icon | Extra process |
|---|---|---|
| KDE Plasma 6 | Permanent: applet in the system tray | None |
| GNOME 45 and later | Permanent: extension in Quick Settings | None |
| Xfce | Permanent: Generic Monitor plugin, command `hidedgpu status --genmon` | A few milliseconds per refresh |
| Waybar | Permanent: custom module, `exec` = `hidedgpu status --json`, `return-type` = `json` | A few milliseconds per refresh |
| Anything with a tray | Temporary: start "NVIDIA GPU Visibility" from the menu | Exits after one action, or after 60 seconds unused |

Panels only load QML (Plasma) or JavaScript (GNOME), so these two applets cannot be
written in Rust. They contain no GPU logic: they run the `hidedgpu` command and
show its answer.

To turn them on after installing:

- **Plasma:** right-click the tray's arrow, choose *Configure System Tray*, then
  *Entries*, and set *NVIDIA GPU Visibility* to *Always shown*. If it is not
  listed, log out and back in.
- **GNOME:** log out and back in, then run
  `gnome-extensions enable hidedgpu@hidedgpu.github.io`.

## Install

You need Rust 1.89 or later, a C linker, and polkit with `pkexec`.

| Distribution | Command |
|---|---|
| Arch, CachyOS | `sudo pacman -S --needed rust polkit` |
| Fedora | `sudo dnf install cargo gcc polkit` |
| openSUSE | `sudo zypper install cargo gcc polkit` |
| Debian 13, Ubuntu 24.04 and later | `sudo apt install build-essential rustup pkexec && rustup default stable` |

If your distribution's Rust is too old, use [rustup](https://rustup.rs). Then:

```sh
cargo build --release
sudo ./install.sh
hidedgpu check      # says whether the GPU can be hidden, and changes nothing
```

To install under `/usr` instead, for example in a package:

```sh
HIDEDGPU_HELPER=/usr/libexec/hidedgpu-helper cargo build --release
PREFIX=/usr DESTDIR=/path/to/package ./install.sh
```

Every hide and restore asks for an administrator password. To skip that, see
`contrib/49-hidedgpu-nopasswd.rules`.

## Setup for `hide --remove`

Plain `hide` needs none of this. `hidedgpu check --remove` tells you whether
`--remove` does.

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

Of `hide`:

- **It needs systemd with cgroup v2**, the default on all current major
  distributions. Otherwise it refuses, and `--remove` still works.
- **The GPU must be able to sleep while it is open.** That takes NVIDIA's fine-grained
  power management: a Turing (GTX 16, RTX 20) or later GPU, and
  `NVreg_DynamicPowerManagement=0x02` or a driver that defaults to it. hidedgpu says
  whether the GPU went to sleep.
- **It covers what users run, not system services** or containers that a system
  service starts, such as Docker's.
- **Compositors are exempt only if they run in a service of their own**, as on Plasma
  and GNOME, or with uwsm. Others, and Xorg, keep what they have open, but cannot open
  the GPU again until it is restored.
- **If you log out while the GPU is hidden**, the next session starts without it.
  After restoring it, log in again to use monitors on its ports.
- It does not work with several NVIDIA GPUs, because they share `/dev/nvidiactl`.

Of `hide --remove`:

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

Of both:

- They are refused when the NVIDIA GPU is the primary GPU or there is no other GPU.
- They do not survive a reboot.
- nouveau and the NVK driver are not supported.
- `install.sh` does not work on image-based systems such as Fedora Silverblue, where
  `/usr` is read-only.

## Uninstall

```sh
sudo ./uninstall.sh
```

This restores the GPU first if it is hidden, and lists the optional files you may
have added yourself.

## Development

```sh
cargo test                            # needs no root and no NVIDIA GPU
cargo build --no-default-features     # without the temporary tray icon
```

`hidedgpu-helper` is the only part that runs as root. It uses only the standard
library and `libc`, and accepts nothing but a verb, two fixed options and a PCI
address.

[nvpci]: https://github.com/NVIDIA/open-gpu-kernel-modules/blob/620.85.02/kernel-open/nvidia/nv-pci.c
[pcic]: https://github.com/torvalds/linux/blob/master/drivers/pci/pci.c
