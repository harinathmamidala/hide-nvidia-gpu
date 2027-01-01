//! Reading PCI devices from sysfs.

use crate::sys::Sys;
use std::fmt;

const DEVICES: &str = "/sys/bus/pci/devices";
const NVIDIA: u32 = 0x10de;

/// A PCI address such as `0000:01:00.0`. Always well-formed, so it is safe to
/// build a path from.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Bdf(String);

impl Bdf {
    pub fn parse(s: &str) -> Option<Bdf> {
        let hex = |s: &str, len: std::ops::RangeInclusive<usize>| {
            len.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
        };
        let mut parts = s.split(':');
        let (domain, bus, rest) = (parts.next()?, parts.next()?, parts.next()?);
        let (device, function) = rest.split_once('.')?;
        let ok = parts.next().is_none()
            && hex(domain, 4..=8)
            && hex(bus, 2..=2)
            && hex(device, 2..=2)
            && hex(function, 1..=1);
        ok.then(|| Bdf(s.to_ascii_lowercase()))
    }
    /// `0000:01`
    pub fn bus(&self) -> &str {
        &self.0[..self.0.len() - 5]
    }
    /// `0000:01:00.`, shared by all functions of one physical device.
    fn slot(&self) -> &str {
        &self.0[..self.0.len() - 1]
    }
    pub fn dir(&self) -> String {
        format!("{DEVICES}/{}", self.0)
    }
    /// The older interface to the same configuration space as `config`.
    fn proc_file(&self) -> String {
        let (bus, rest) = self.0.split_at(self.0.len() - 5);
        format!("/proc/bus/pci/{}/{}", bus.strip_prefix("0000:").unwrap_or(bus), &rest[1..])
    }
    pub fn file(&self, name: &str) -> String {
        format!("{DEVICES}/{}/{name}", self.0)
    }
}

impl fmt::Display for Bdf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn hex(sys: &dyn Sys, path: &str) -> Option<u32> {
    u32::from_str_radix(sys.read(path)?.trim_start_matches("0x"), 16).ok()
}

pub fn all(sys: &dyn Sys) -> Vec<Bdf> {
    sys.list(DEVICES).iter().filter_map(|n| Bdf::parse(n)).collect()
}

pub fn class(sys: &dyn Sys, bdf: &Bdf) -> u32 {
    hex(sys, &bdf.file("class")).unwrap_or(0)
}

pub fn is_display(sys: &dyn Sys, bdf: &Bdf) -> bool {
    class(sys, bdf) >> 16 == 0x03
}

pub fn driver(sys: &dyn Sys, bdf: &Bdf) -> Option<String> {
    sys.link_name(&bdf.file("driver"))
}

pub fn is_present(sys: &dyn Sys, bdf: &Bdf) -> bool {
    sys.exists(&bdf.dir())
}

/// The kernel deletes the `remove` file as the first step of removing a
/// device. If the device is still there without it, removal is stuck.
pub fn is_being_removed(sys: &dyn Sys, bdf: &Bdf) -> bool {
    is_present(sys, bdf) && !sys.exists(&bdf.file("remove"))
}

/// NVIDIA display functions currently on the bus.
pub fn nvidia_gpus(sys: &dyn Sys) -> Vec<Bdf> {
    all(sys)
        .into_iter()
        .filter(|b| hex(sys, &b.file("vendor")) == Some(NVIDIA) && is_display(sys, b))
        .collect()
}

/// Every function of the same card: graphics, HDMI audio, USB-C controller...
pub fn functions(sys: &dyn Sys, gpu: &Bdf) -> Vec<Bdf> {
    all(sys).into_iter().filter(|b| b.slot() == gpu.slot()).collect()
}

/// The PCIe port above a device. Devices are nested below it in sysfs.
pub fn parent_bridge(sys: &dyn Sys, bdf: &Bdf) -> Option<Bdf> {
    let real = sys.path(&bdf.dir()).canonicalize().ok()?;
    Bdf::parse(real.parent()?.file_name()?.to_str()?)
}

/// Ports with nothing behind them: where a hidden GPU could be.
pub fn empty_bridges(sys: &dyn Sys) -> Vec<Bdf> {
    all(sys)
        .into_iter()
        .filter(|b| class(sys, b) >> 8 == 0x0604)
        .filter(|b| !sys.list(&b.dir()).iter().any(|n| Bdf::parse(n).is_some()))
        .collect()
}

/// Files that power the GPU up when they are merely read. Hardware information
/// tools read them, and cope when they cannot. Names, IDs and power state are in
/// other files, which do not wake it.
pub fn waking_files(sys: &dyn Sys, gpu: &Bdf) -> Vec<String> {
    // Every attribute for which the kernel's pci-sysfs.c powers the device up.
    // (Which ones do depends on the version: max_link_speed only on some before 6.12.)
    const WAKING: [&str; 8] = [
        "config",
        "current_link_speed",
        "current_link_width",
        "max_link_speed",
        "max_link_width",
        "serial_number",
        "secondary_bus_number",
        "subordinate_bus_number",
    ];
    let of_device = |d: &Bdf| {
        let mut files: Vec<String> = WAKING.iter().map(|n| d.file(n)).collect();
        let names = sys.list(&d.dir());
        let resize = names.iter().filter(|n| n.starts_with("resource") && n.ends_with("_resize"));
        files.extend(resize.map(|n| d.file(n)));
        files.push(d.proc_file());
        files
    };
    let mut files = Vec::new();
    for f in functions(sys, gpu) {
        files.extend(of_device(&f));
        // Asking the HDMI audio codec anything starts the whole card.
        for codec in sys.list(&f.dir()).iter().filter(|n| n.starts_with("hdaudio")) {
            files.push(f.file(&format!("{codec}/widgets")));
        }
        for card in sys.list(&f.file("sound")).iter().filter(|n| n.starts_with("card")) {
            let dir = format!("/proc/asound/{card}");
            files.extend(
                sys.list(&dir).iter().filter(|n| n.starts_with("codec#")).map(|n| format!("{dir}/{n}")),
            );
        }
    }
    // Waking a port wakes everything behind it.
    let mut port = parent_bridge(sys, gpu);
    while let Some(b) = port {
        files.extend(of_device(&b));
        port = parent_bridge(sys, &b);
    }
    files.retain(|f| sys.exists(f));
    files
}

/// The card and render nodes, in the order in which the kernel removes them.
pub fn drm_nodes(sys: &dyn Sys, gpu: &Bdf) -> Vec<String> {
    sys.list(&gpu.file("drm"))
        .into_iter()
        .filter(|n| n.starts_with("card") || n.starts_with("renderD"))
        .collect()
}

pub fn model(sys: &dyn Sys, gpu: &Bdf) -> String {
    sys.read(&format!("/proc/driver/nvidia/gpus/{gpu}/information"))
        .and_then(|t| {
            let line = t.lines().find(|l| l.starts_with("Model:"))?.to_string();
            Some(line.split_once(':')?.1.trim().to_string())
        })
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "NVIDIA GPU".into())
}

/// The N in /dev/nvidiaN.
pub fn nvidia_minor(sys: &dyn Sys, gpu: &Bdf) -> Option<u32> {
    sys.read(&format!("/proc/driver/nvidia/gpus/{gpu}/information"))?
        .lines()
        .find(|l| l.starts_with("Device Minor:"))?
        .split_once(':')?
        .1
        .trim()
        .parse()
        .ok()
}

/// "D0", "D3cold"...
pub fn power_state(sys: &dyn Sys, bdf: &Bdf) -> Option<String> {
    sys.read(&bdf.file("power_state"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_validated() {
        let b = Bdf::parse("0000:01:00.0").unwrap();
        assert_eq!((b.bus(), b.slot()), ("0000:01", "0000:01:00."));
        assert_eq!(b.proc_file(), "/proc/bus/pci/01/00.0");
        assert_eq!(Bdf::parse("10000:E1:00.0").unwrap().proc_file(), "/proc/bus/pci/10000:e1/00.0");
        for bad in ["", "01:00.0", "0000:01:00", "0000:01:00.0/..", "../0:01:00.0", "0000:01:00.0\n", "0000:01:00.0:1"] {
            assert!(Bdf::parse(bad).is_none(), "{bad:?}");
        }
    }
}
