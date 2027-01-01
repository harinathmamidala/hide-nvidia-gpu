# How it works

This page is about plain `hidedgpu hide`. The stricter `hide --remove` has
[its own page](remove.md).

## Hiding

`hide` attaches a small filter to the cgroup `/user.slice`, which contains
everything that users run. The kernel consults it whenever a process opens a device
node, and it answers "not permitted" for the GPU's nodes: `/dev/nvidia*`, and its
own `/dev/dri` and `/dev/i2c` entries. systemd's `DeviceAllow=` and container device
rules use the same kernel feature.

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

## What about the desktop itself?

The desktop may keep the GPU open. That does not stop a GPU with fine-grained power
management from sleeping, and taking it away could crash the session.

| Desktop | While the GPU is hidden |
|---|---|
| KWin and GNOME Shell | Exempt from the filter, because they run in a systemd service of their own |
| Xorg, started by a login manager (Xfce, Cinnamon, MATE, LXQt...) | Not affected, because it runs as a system service |
| Sway, Hyprland, COSMIC and others that share a session with their applications | Keep what they have open, but cannot open the GPU again until it is restored |

If you log in while the GPU is hidden, the new session works, but without the NVIDIA GPU.

## Restoring

`restore` detaches the filter, checks with the kernel that it is gone, and puts the
file permissions back. The state always comes from the kernel. `/run/hidedgpu/state`
records what to put back, and restore also works without it. Both live in memory, so
a reboot always makes the GPU available again.

## Why not something simpler

| Mechanism | Problem |
|---|---|
| Changing permissions on `/dev/nvidia*` | Does not apply to root, and NVIDIA's setuid `nvidia-modprobe` resets them |
| Environment variables that select the other GPU | Every program is free to ignore them |
| Only unbinding the driver | Hangs like removal does. NVIDIA's udev rule also sets `power/control=on` on unbind, which keeps the GPU powered |
| `vfio-pci` | Needs the same unbinding |

## Why there is no ordinary tray icon

**A permanent tray icon and "no running process" exclude each other on Linux.** In
the StatusNotifierItem protocol used by KDE, Xfce, GNOME's AppIndicator extension
and others, an icon is an object that a running program offers over D-Bus. In the
older X11 protocol, it is a window of a running program. When the program exits,
the icon disappears. No launcher or file format gets around this.

The way out is to let the desktop's own panel, which runs anyway, show the icon. Panels
only load QML (Plasma) or JavaScript (GNOME), so these two applets cannot be written in
Rust. They contain no GPU logic: they run the `hidedgpu` command and show its answer.

## What runs as root

Only `hidedgpu-helper`, started through polkit for one operation at a time. It uses only
the standard library and `libc`, and accepts nothing but a verb, two fixed options and a
PCI address. Ctrl-C does not interrupt it halfway.
