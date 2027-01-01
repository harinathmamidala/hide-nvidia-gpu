//! What state the GPU is really in, according to the kernel.

use crate::pci::{self, Bdf};
use crate::holders::USERS;
use crate::state::{Phase, State};
use crate::sys::Sys;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    /// On the bus, with the NVIDIA driver attached.
    Available,
    /// Blocked for applications, or removed from the bus by us.
    Hidden,
    /// On the bus but not usable: no NVIDIA driver, or functions missing.
    Degraded,
    /// The kernel has started removing it and is waiting for it to be closed.
    Stuck,
    /// No NVIDIA GPU, and no record of hiding one.
    Absent,
}

impl Visibility {
    pub fn id(self) -> &'static str {
        match self {
            Visibility::Available => "available",
            Visibility::Hidden => "hidden",
            Visibility::Degraded => "degraded",
            Visibility::Stuck => "stuck",
            Visibility::Absent => "absent",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Status {
    pub visibility: Visibility,
    pub gpu: Option<Bdf>,
    pub model: String,
    pub detail: String,
    /// Hidden by blocking applications, not by removing it from the bus.
    pub blocked: bool,
}

/// Device nodes that show whether the block is in place.
pub fn probe_paths(sys: &dyn Sys, gpu: &Bdf) -> Vec<String> {
    let drm = pci::drm_nodes(sys, gpu).into_iter().map(|n| format!("/dev/dri/{n}"));
    drm.chain(["/dev/nvidiactl".to_string()]).collect()
}

fn is_blocked(sys: &dyn Sys, state: Option<&State>, gpu: &Bdf) -> bool {
    if sys.is_denied(&probe_paths(sys, gpu)) {
        return true;
    }
    // From inside an exempt cgroup, as when GNOME Shell asks, or outside all
    // user sessions, nothing is denied. Root can ask the kernel; others have to
    // trust the record, which disappears on reboot just like the block does.
    sys.block_attached().unwrap_or_else(|| {
        state.filter(|s| s.phase == Phase::Hidden).and_then(|s| s.blocked_except.as_ref()).is_some_and(
            |except| sys.own_cgroup().is_none_or(|own| except.contains(&own) || !own.starts_with(USERS)),
        )
    })
}

pub fn status(sys: &dyn Sys) -> Status {
    let state = State::load(sys);
    let gpus = pci::nvidia_gpus(sys);
    // With several GPUs, describe the one that was hidden, else the first.
    let recorded = state.as_ref().filter(|s| !gpus.contains(&s.gpu));
    if let Some(s) = recorded {
        return Status {
            visibility: Visibility::Hidden,
            gpu: Some(s.gpu.clone()),
            model: s.model.clone(),
            detail: match s.bridge.as_ref().and_then(|b| pci::power_state(sys, b)) {
                Some(p) if p == "D3cold" => "Removed from the PCI bus; its PCIe port is powered off".into(),
                Some(p) => format!("Removed from the PCI bus; its PCIe port is in {p}"),
                None => "Removed from the PCI bus".into(),
            },
            blocked: false,
        };
    }
    let Some(gpu) = gpus.first().cloned() else {
        return Status {
            visibility: Visibility::Absent,
            gpu: None,
            model: "NVIDIA GPU".into(),
            detail: "No NVIDIA GPU on the PCI bus, and none was hidden since boot. \
                     If you expect one, try \"hidedgpu restore\""
                .into(),
            blocked: false,
        };
    };
    let gpu = match &state {
        Some(s) if gpus.contains(&s.gpu) => s.gpu.clone(),
        _ => gpu,
    };
    if is_blocked(sys, state.as_ref(), &gpu) {
        let power = pci::power_state(sys, &gpu).unwrap_or_else(|| "unknown".into());
        return Status {
            visibility: Visibility::Hidden,
            model: pci::model(sys, &gpu),
            gpu: Some(gpu),
            detail: format!("Applications cannot open it, only the desktop can; power state {power}"),
            blocked: true,
        };
    }
    let missing: Vec<String> = state
        .iter()
        .flat_map(|s| &s.functions)
        .filter(|f| !pci::is_present(sys, &f.bdf))
        .map(|f| f.bdf.to_string())
        .collect();
    let (visibility, detail) = if pci::functions(sys, &gpu).iter().any(|f| pci::is_being_removed(sys, f)) {
        (Visibility::Stuck, "The kernel is waiting for a program to close the GPU before removing it".into())
    } else {
        match pci::driver(sys, &gpu) {
            Some(d) if d == "nvidia" && missing.is_empty() => {
                let power = pci::power_state(sys, &gpu).unwrap_or_else(|| "unknown".into());
                (Visibility::Available, format!("Ready to use; power state {power}"))
            }
            Some(d) if d == "nvidia" => {
                (Visibility::Degraded, format!("Part of the card is missing: {}", missing.join(", ")))
            }
            Some(d) => (Visibility::Degraded, format!("Attached to the \"{d}\" driver instead of \"nvidia\"")),
            None => (Visibility::Degraded, "On the PCI bus, but no driver is attached".into()),
        }
    };
    Status { visibility, model: pci::model(sys, &gpu), gpu: Some(gpu), detail, blocked: false }
}
