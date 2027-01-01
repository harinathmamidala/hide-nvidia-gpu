First release.

- `hidedgpu hide` blocks the NVIDIA GPU for all applications, so that it can stay asleep. `hidedgpu restore` brings it back. Neither needs a reboot or a logout, and nothing runs in the background.
- Programs that are using the GPU are named first, so that you can close them.
- System monitors can run without waking the hidden GPU.
- Applets for KDE Plasma 6 and GNOME 46 or later, a module for Xfce and Waybar, and a temporary tray icon for other desktops.

The archive contains static programs for x86_64 that run on every distribution with systemd. Unpack it and run `sudo ./install.sh`.
