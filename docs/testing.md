# How it is tested

Three kinds of tests, from fast to real.

## 1. Simulated system

```sh
cargo test      # needs no root and no NVIDIA GPU
```

33 tests run the hide and restore logic against a simulated PCI bus and filter. They
cover failures at every step, rollback, lost records and crash recovery.

## 2. Real kernels and desktops, imitation GPU

Test servers have no NVIDIA card. So [`tests/vm/fakegpu`](../tests/vm/fakegpu) contains a
small kernel module that imitates one: a PCIe port with a GPU and its HDMI audio behind
it, and a driver that is called `nvidia` and provides the same device nodes. It falls
asleep when unused, and the kernel wakes it for the same reasons as a real one.
Everything else is real: the kernel, systemd, polkit and the desktops.

[`tests/vm/run.sh`](../tests/vm/run.sh) starts a distribution's official cloud image in a
virtual machine, installs the release archive, and checks among other things that:

- programs, user services and root in a session cannot open the GPU while it is hidden,
  but system services and the other GPU still work
- it falls asleep, and reading everything that a program may read about it does not wake
  it
- it stays hidden after systemd reloads and after suspend, and is back after a reboot
- it refuses, and names the program, while the GPU is in use
- restoring works after the helper was killed at 15 different moments
- operations started in parallel leave a consistent state
- file permissions are exactly as before
- uninstalling while the GPU is hidden restores it first
- the kernel logs no errors

With a desktop installed as well, it checks that the desktop keeps its access and keeps
running, that a new login works while the GPU is hidden, and that the icons show the
right state. On Plasma and GNOME, it clicks through the applets with the mouse. The
screenshots in the README come from these runs.

GitHub runs all of this for every change; see the *Actions* tab. To run one yourself, on
a computer with KVM, `qemu-system-x86_64` and `cloud-localds`:

```sh
rustup target add x86_64-unknown-linux-musl
packaging/make-archive.sh
tests/vm/run.sh dist/hidedgpu-x86_64-linux.tar.gz fedora-44 gnome
```

Never load the imitation GPU on a real computer.

## 3. Real hardware

The imitation GPU cannot prove that a real card sleeps. That was tested on one laptop:
GTX 1650, NVIDIA driver 620.85.02, CachyOS, Plasma 6.8 on Wayland.

| What | Result |
|---|---|
| `hide` | The GPU went to sleep (D3cold). Info Center was denied it and found only the Intel GPU |
| `restore` | Vulkan programs could use the GPU again. It went back to sleep by itself after 22 seconds |
| KWin | Kept running. Having the GPU open did not keep it awake: D3cold in 20 of 20 samples |
| System monitors while hidden | In a sandbox with the same files protected, `inxi`, `lspci`, `fastfetch`, Mission Center, `nvtop`, `btop`, Info Center, `glxinfo`, `eglinfo`, `vulkaninfo` and `nvidia-smi` did not wake it |
| `hide --remove` | **Not tested on real hardware yet** |

Reports from other laptops are welcome: please open an issue with the output of
`hidedgpu check`, `hidedgpu hide` and `hidedgpu restore`.
