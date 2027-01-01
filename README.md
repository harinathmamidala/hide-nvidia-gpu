# hide-nvidia-gpu

**Hide your laptop's NVIDIA GPU from every app, so that it stays asleep. Bring it back
with one click. No reboot, no logout, no driver changes.**

On hybrid laptops, any program that looks for a GPU can wake the NVIDIA card and drain
the battery. `hidedgpu` makes the card unavailable to all applications until you want
it back. Your desktop keeps running undisturbed.

```console
$ hidedgpu hide
NVIDIA GeForce GTX 1650 is now hidden from applications. It is asleep (D3cold).

$ nvidia-smi
Failed to initialize NVML: Insufficient Permissions

$ hidedgpu restore
NVIDIA GeForce GTX 1650 is available again.
```

- **Nothing runs in the background.** The Linux kernel does the blocking.
- **It warns you first.** If programs are using the GPU, it names them and changes nothing.
- **It checks the result** and never reports a success that did not happen.
- **It is always reversible.** `hidedgpu restore` or a reboot brings the GPU back.

| Available | In use | Hidden |
|:---:|:---:|:---:|
| <img src="docs/images/plasma-available.png" width="270" alt="Plasma applet: the GPU is available, with a button to hide it"> | <img src="docs/images/plasma-in-use.png" width="270" alt="Plasma applet: a program is using the GPU, with a button to hide it anyway"> | <img src="docs/images/plasma-hidden.png" width="270" alt="Plasma applet: the GPU is hidden, with a button to restore it"> |

## Install

You need a hybrid laptop (Intel or AMD graphics plus NVIDIA), NVIDIA's own driver,
and systemd. Download the latest release. It works on every distribution:

```sh
curl -LO https://github.com/harinathmamidala/hide-nvidia-gpu/releases/latest/download/hidedgpu-x86_64-linux.tar.gz
tar xzf hidedgpu-x86_64-linux.tar.gz
cd hidedgpu-x86_64-linux
sudo ./install.sh
hidedgpu check      # says whether the GPU can be hidden, and changes nothing
```

It also needs polkit's `pkexec`, which desktops normally bring along. If it is missing:

| Distribution | Command |
|---|---|
| Arch, CachyOS, Manjaro, EndeavourOS | `sudo pacman -S --needed polkit` |
| Fedora | `sudo dnf install polkit` |
| openSUSE | `sudo zypper install pkexec` |
| Debian, Ubuntu, Linux Mint, Pop!_OS | `sudo apt install pkexec` (before Debian 12 and Ubuntu 24.04: `policykit-1`) |

<details>
<summary>Build it yourself</summary>

You need Rust 1.89 or later and a C linker.

| Distribution | Command |
|---|---|
| Arch, CachyOS | `sudo pacman -S --needed rust polkit` |
| Fedora | `sudo dnf install cargo gcc polkit` |
| openSUSE Tumbleweed | `sudo zypper install cargo gcc polkit` |
| Debian 13, Ubuntu 24.04 and later | `sudo apt install build-essential rustup pkexec && rustup default stable` |

```sh
git clone https://github.com/harinathmamidala/hide-nvidia-gpu
cd hide-nvidia-gpu
cargo build --release
sudo ./install.sh
```

To install under `/usr` instead, for example in a package:

```sh
HIDEDGPU_HELPER=/usr/libexec/hidedgpu-helper cargo build --release
PREFIX=/usr DESTDIR=/path/to/package ./install.sh
```

</details>

## Tray icon

The icon shows whether the GPU is available or hidden. Clicking it lets you change that.

### KDE Plasma 6

The applet appears in the system tray by itself. If it does not, log out and back in.
To always show it, right-click the tray's arrow, choose *Configure System Tray*, then
*Entries*, and set *NVIDIA GPU Visibility* to *Always shown*.

### GNOME 46 and later

Ubuntu 22.04 and Debian 12 have an older GNOME. There, right-click **NVIDIA GPU
Visibility** in the application menu, or set a keyboard shortcut for
`hidedgpu toggle --notify`.

Log out and back in after installing, then turn the extension on:

```sh
gnome-extensions enable hidedgpu@hidedgpu.github.io
```

It adds a button to Quick Settings, and an icon to the top bar:

| Available | Hidden |
|:---:|:---:|
| <img src="docs/images/gnome-available.png" width="360" alt="GNOME Quick Settings with the NVIDIA GPU button turned on"> | <img src="docs/images/gnome-hidden.png" width="360" alt="GNOME Quick Settings with the NVIDIA GPU button turned off"> |

If programs are using the GPU, it asks first:

<img src="docs/images/gnome-in-use.png" width="480" alt="GNOME notification that names the program using the GPU, with the button Hide Anyway">

### Xfce

Add the panel item *Generic Monitor* and set its command to `hidedgpu status --genmon`.
Turn off the label. Clicking the icon hides or restores the GPU.

| Available | Hidden |
|:---:|:---:|
| <img src="docs/images/xfce-available.png" width="300" alt="Xfce panel with the icon for an available GPU"> | <img src="docs/images/xfce-hidden.png" width="300" alt="Xfce panel with the icon for a hidden GPU"> |

### Sway, Hyprland and others with Waybar

Add `"custom/gpu"` to a module list in `~/.config/waybar/config`, and this module:

```json
"custom/gpu": {
    "exec": "hidedgpu status --json",
    "return-type": "json",
    "format": "GPU {alt}",
    "interval": 5,
    "on-click": "hidedgpu toggle --notify"
}
```

### Cinnamon, LXQt, MATE, COSMIC and others

Start **NVIDIA GPU Visibility** from the application menu. It shows a tray icon until
you have used it once, or for a minute. Right-click the menu entry to hide or restore the
GPU directly.

It does not stay, because on Linux an ordinary tray icon only exists while its program
runs, and hidedgpu never leaves a program running. A keyboard shortcut for
`hidedgpu toggle --notify` works everywhere. MATE only shows such icons if its panel has
an *Indicator Applet*.

## Command line

| Command | What it does |
|---|---|
| `hidedgpu` | Shows whether the GPU is available or hidden, and whether it sleeps |
| `hidedgpu check` | Says whether it can be hidden now, and by which programs it is used |
| `hidedgpu hide` | Hides it |
| `hidedgpu hide --force` | Hides it even if programs use it. They keep it until they exit |
| `hidedgpu restore` | Brings it back |
| `hidedgpu toggle` | Does whichever of the two applies. Good for a keyboard shortcut |

`hidedgpu --help` lists the rest, such as JSON output for status bars.

Hiding and restoring ask for your password. To skip that, install this rule. Any
program in your session can then hide and restore the GPU without asking:

```sh
sudo install -m 644 contrib/49-hidedgpu-nopasswd.rules /etc/polkit-1/rules.d/
```

On Debian and Ubuntu, first replace `wheel` with `sudo` in that file. Ubuntu 22.04 needs
[another file](contrib/hidedgpu-nopasswd.pkla) instead; it says where to put it.

## Tested on

Every change is tested in virtual machines with these systems:

| Distribution | Kernel | Desktops |
|---|---|---|
| Arch Linux | 7.3 | Plasma 6.8, GNOME 51 |
| Debian 12 | 6.1 | |
| Debian 13 | 6.12 | Plasma 6.3, GNOME 48, Xfce, Cinnamon, MATE, LXQt |
| Fedora 43 | 7.3 | |
| Fedora 44 | 7.3 | GNOME 50, Sway with Waybar, COSMIC |
| openSUSE Leap 16 | 6.12 | |
| openSUSE Tumbleweed | 7.4 | |
| Ubuntu 22.04 | 5.15 | |
| Ubuntu 24.04 | 6.8 | GNOME 46 |
| Ubuntu 26.04 | 7.0 | |

Virtual machines have no NVIDIA card, so these tests use an imitation: a small driver
that creates the same device files, and sleeps and wakes like the real one. The pictures
above show it too. [How it is tested](docs/testing.md) has the details.

**With a real card, it has been tested on one laptop so far**: a GTX 1650 with driver 620
on CachyOS, with Plasma 6.8 on Wayland. If you try it on another one, please
[say how it went][issues].

## Good to know

- **Hidden means unusable, not invisible.** `lspci` and system monitors still list the
  card by name, but cannot use or wake it. (On Ubuntu 22.04, `lspci` leaves it out.)
- **Programs running as root outside your session, system services and Docker containers
  are not blocked.** `sudo lspci` can wake the card for about 20 seconds.
- **Log out only after restoring it.** If you log in while the GPU is hidden, the new
  session starts without it. Restore it, then log in again to use monitors that are
  connected to its ports.
- **To sleep, the GPU needs NVIDIA's fine-grained power management**: a GTX 16, RTX 20
  or newer, with a driver that has it turned on. `hidedgpu hide` tells you whether the
  GPU went to sleep.
- **Not supported:** computers where the NVIDIA GPU is the only or primary one, several
  NVIDIA GPUs, the nouveau driver, and systems without systemd. `install.sh` does not
  work where `/usr` is read-only, as on Fedora Silverblue.

## If something goes wrong

| Message | Exit code | Meaning |
|---|---|---|
| These programs are using the GPU | 6 | Nothing was changed. Close them, or use `--force` |
| Nothing was changed | 2 | It cannot be hidden. The message says why |
| The GPU is still available | 3 | Hiding did not work and was undone |
| Anything else | 4, 5 | Run `hidedgpu restore` again. That is always safe |

A reboot always makes the GPU available again. `journalctl -t hidedgpu` shows what was
done. When you [report a problem][issues], please include that and the output of
`hidedgpu check`.

## Uninstall

Run this in the folder that you installed from. It restores the GPU first if needed.

```sh
sudo ./uninstall.sh
```

## More

- [How it works](docs/how-it-works.md), and why simpler ways do not
- [Taking the GPU off the PCI bus](docs/remove.md) with `hide --remove`, for GPUs that
  cannot sleep while the desktop has them open
- [How it is tested](docs/testing.md)

MIT licensed. Not affiliated with NVIDIA.

[issues]: https://github.com/harinathmamidala/hide-nvidia-gpu/issues
