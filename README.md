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

<!-- SCREENSHOTS -->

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

<!-- TRAY -->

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

On Debian and Ubuntu, first replace `wheel` with `sudo` in that file.

## Tested on

<!-- TESTED -->

## Good to know

- **Hidden means unusable, not invisible.** `lspci` and system monitors still list the
  card by name, but cannot use or wake it.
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
