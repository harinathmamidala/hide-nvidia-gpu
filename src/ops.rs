//! Hiding and restoring.
//!
//! Block:   check that no application uses the GPU -> make the kernel deny it
//!          to applications -> check again -> confirm that it is denied ->
//!          make the files private that wake it when they are read.
//! Remove:  check everything -> ask desktops to let go -> check again ->
//!          remove from the bus -> confirm it is gone.
//! Restore: unblock; or wake the PCIe port -> rescan below it -> wait for the
//!          driver -> put settings back -> confirm the GPU really starts.

use crate::holders::{Holder, Kind, Node, NodeSet};
use crate::holders::USERS;
use crate::pci::{self, Bdf, drm_nodes};
use crate::state::{Phase, SavedFunction, State};
use crate::status::{Visibility, probe_paths, status};
use crate::sys::{Isolated, Sys};
use std::fmt;
use std::time::Duration;

const NVIDIA_MAJOR: u32 = 195;
const DRM_MAJOR: u32 = 226;
const SOUND_MAJOR: u32 = 116;
const I2C_MAJOR: u32 = 89;

const RELEASE_TIMEOUT: Duration = Duration::from_secs(6);
const REMOVE_TIMEOUT: Duration = Duration::from_secs(20);
const RESCAN_TIMEOUT: Duration = Duration::from_secs(30);
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
/// The driver suspends an idle GPU after a few seconds.
const SLEEP_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(200);

/// Why an operation did not succeed, by what it means for the GPU.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Nothing was changed.
    Refused(Vec<String>),
    /// Nothing was changed, because these applications use the GPU.
    InUse(Vec<String>),
    /// Something was changed, and then put back.
    RolledBack(String),
    /// The kernel is blocked and will finish by itself.
    Stuck(String),
    /// The GPU is not in the requested state. Running restore again is safe.
    Failed(String),
}

impl Error {
    pub fn exit_code(&self) -> u8 {
        match self {
            Error::Refused(_) => 2,
            Error::RolledBack(_) => 3,
            Error::Stuck(_) => 4,
            Error::Failed(_) => 5,
            Error::InUse(_) => 6,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Refused(why) if why.len() == 1 => write!(f, "Nothing was changed. {}", why[0]),
            Error::Refused(why) => {
                write!(f, "Nothing was changed, for these reasons:")?;
                why.iter().try_for_each(|w| write!(f, "\n- {w}"))
            }
            Error::InUse(apps) => {
                write!(f, "These programs are using the GPU. Close them, then try again:")?;
                apps.iter().try_for_each(|a| write!(f, "\n- {a}"))
            }
            Error::RolledBack(m) => write!(f, "The GPU is still available. {m}"),
            Error::Stuck(m) | Error::Failed(m) => f.write_str(m),
        }
    }
}

fn refuse<T>(why: impl Into<String>) -> Result<T, Error> {
    Err(Error::Refused(vec![why.into()]))
}

/// Poll `done` until it is true or `timeout` has passed.
fn wait_until(sys: &dyn Sys, timeout: Duration, mut done: impl FnMut() -> bool) -> bool {
    let mut waited = Duration::ZERO;
    loop {
        if done() {
            return true;
        }
        if waited >= timeout {
            return false;
        }
        sys.sleep(POLL);
        waited += POLL;
    }
}

// ---------------------------------------------------------------- inspection

/// What has to be known about a GPU before it can be removed.
struct Plan {
    gpu: Bdf,
    functions: Vec<Bdf>,
    nodes: NodeSet,
    /// uevent files of the nodes that desktops release when told to.
    announce: Vec<String>,
    had_drm: bool,
}

fn device_number(sys: &dyn Sys, path: &str) -> Option<(u32, u32)> {
    let text = sys.read(path)?;
    let (major, minor) = text.split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn inspect(sys: &dyn Sys, gpu: &Bdf) -> Plan {
    let functions = pci::functions(sys, gpu);
    let mut nodes = Vec::new();
    let mut announce = Vec::new();

    // /dev/nvidiactl and friends are shared between GPUs. Whoever has them
    // open may have attached this GPU to them, and there is no way to tell.
    if pci::nvidia_gpus(sys).len() == 1 {
        nodes.push((NVIDIA_MAJOR, None, "/dev/nvidia*".to_string(), Kind::Pinned));
    } else {
        for (minor, name) in [
            (pci::nvidia_minor(sys, gpu), "nvidia"),
            (Some(254), "nvidia-modeset"),
            (Some(255), "nvidiactl"),
        ] {
            if let Some(minor) = minor {
                let n = if name == "nvidia" { format!("/dev/nvidia{minor}") } else { format!("/dev/{name}") };
                nodes.push((NVIDIA_MAJOR, Some(minor), n, Kind::Pinned));
            }
        }
    }
    for line in sys.read("/proc/devices").unwrap_or_default().lines() {
        if let Some((major, "nvidia-uvm")) = line.trim().split_once(' ')
            && let Ok(major) = major.parse()
        {
            nodes.push((major, None, "/dev/nvidia-uvm*".into(), Kind::Pinned));
        }
    }

    let drm = drm_nodes(sys, gpu);
    for name in &drm {
        let dir = gpu.file(&format!("drm/{name}"));
        if let Some((major, minor)) = device_number(sys, &format!("{dir}/dev")) {
            debug_assert_eq!(major, DRM_MAJOR);
            nodes.push((major, Some(minor), format!("/dev/dri/{name}"), Kind::Announced));
        }
        announce.push(format!("{dir}/uevent"));
    }

    for f in &functions {
        // The kernel waits for these to be closed, too.
        for adapter in sys.list(&f.dir()).iter().filter(|n| n.starts_with("i2c-")) {
            let dev = f.file(&format!("{adapter}/i2c-dev/{adapter}/dev"));
            if let Some((major, minor)) = device_number(sys, &dev) {
                debug_assert_eq!(major, I2C_MAJOR);
                nodes.push((major, Some(minor), format!("/dev/{adapter}"), Kind::Pinned));
            }
        }
        for card in sys.list(&f.file("sound")).iter().filter(|n| n.starts_with("card")) {
            let dir = f.file(&format!("sound/{card}"));
            for node in sys.list(&dir) {
                if let Some((major, minor)) = device_number(sys, &format!("{dir}/{node}/dev")) {
                    debug_assert_eq!(major, SOUND_MAJOR);
                    nodes.push((major, Some(minor), format!("/dev/snd/{node}"), Kind::Announced));
                }
            }
            announce.push(format!("{dir}/uevent"));
        }
    }

    Plan {
        gpu: gpu.clone(),
        functions,
        nodes: NodeSet(
            nodes
                .into_iter()
                .map(|(major, minor, label, kind)| Node { major, minor, label, kind })
                .collect(),
        ),
        announce,
        had_drm: !drm.is_empty(),
    }
}

/// Reasons why applications cannot do without this GPU.
fn needed(sys: &dyn Sys, plan: &Plan) -> Vec<String> {
    let mut why = Vec::new();
    let gpu = &plan.gpu;

    match pci::driver(sys, gpu).as_deref() {
        Some("nvidia") | None => {}
        Some(other) => why.push(format!(
            "The GPU is attached to the \"{other}\" driver. Only NVIDIA's own driver is supported."
        )),
    }
    if sys.read(&gpu.file("boot_vga")).as_deref() == Some("1") {
        why.push(
            "The NVIDIA GPU is this computer's primary GPU. Switch the firmware (or MUX switch) \
             to hybrid mode first."
                .into(),
        );
    }
    let other_gpu = pci::all(sys).iter().any(|b| {
        !plan.functions.contains(b)
            && pci::is_display(sys, b)
            && pci::driver(sys, b).is_some()
            && !drm_nodes(sys, b).is_empty()
    });
    if !other_gpu {
        why.push("There is no other working GPU to run the desktop on.".into());
    }
    why
}

/// Reasons, other than open files, why removing this GPU would do harm.
fn hazards(sys: &dyn Sys, plan: &Plan) -> Vec<String> {
    let mut why = needed(sys, plan);
    let gpu = &plan.gpu;
    for card in drm_nodes(sys, gpu).iter().filter(|n| n.starts_with("card")) {
        let prefix = format!("{card}-");
        for connector in sys.list(&gpu.file(&format!("drm/{card}"))) {
            let status = gpu.file(&format!("drm/{card}/{connector}/status"));
            if let Some(name) = connector.strip_prefix(&prefix)
                && sys.read(&status).as_deref() == Some("connected")
            {
                why.push(format!("A display is connected to the NVIDIA GPU ({name}). Unplug it first."));
            }
        }
    }
    // Drivers from before nv_drm_remove() (added between 580.95 and 580.119)
    // keep the GPU open for as long as nvidia_drm is loaded.
    if sys.exists("/sys/module/nvidia_drm") {
        match sys.read("/proc/kallsyms") {
            Some(symbols) if has_symbol(&symbols, "nv_drm_remove", "nvidia_drm") => {}
            Some(_) => why.push(format!(
                "NVIDIA driver {} cannot release a GPU while its nvidia_drm module is loaded. \
                 Update to 580.119 or later.",
                sys.read("/sys/module/nvidia/version").unwrap_or_else(|| "(unknown version)".into())
            )),
            None => why.push("Cannot read /proc/kallsyms to check what the NVIDIA driver supports.".into()),
        }
    }
    for f in &plan.functions {
        for card in sys.list(&f.file("sound")) {
            let number = card.trim_start_matches("card");
            let dir = format!("/proc/asound/card{number}");
            for pcm in sys.list(&dir).iter().filter(|n| n.starts_with("pcm")) {
                for sub in sys.list(&format!("{dir}/{pcm}")).iter().filter(|n| n.starts_with("sub")) {
                    let status = sys.read(&format!("{dir}/{pcm}/{sub}/status"));
                    if status.is_some_and(|s| s != "closed") {
                        why.push("Sound is playing through the GPU's HDMI/DisplayPort output.".into());
                    }
                }
            }
        }
        for bus in sys.list(&f.dir()).iter().filter(|n| is_usb_bus(n)) {
            let number = &bus[3..];
            for device in sys.list(&f.file(bus)) {
                if device.starts_with(&format!("{number}-")) && !device.contains(':') {
                    let name = sys
                        .read(&f.file(&format!("{bus}/{device}/product")))
                        .unwrap_or_else(|| device.clone());
                    why.push(format!("A USB device is connected through the GPU's USB-C port ({name}). Unplug it first."));
                }
            }
        }
    }
    why.sort();
    why.dedup();
    why
}

fn is_usb_bus(name: &str) -> bool {
    name.strip_prefix("usb").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn has_symbol(kallsyms: &str, symbol: &str, module: &str) -> bool {
    kallsyms.lines().any(|l| {
        let mut words = l.split_whitespace().skip(2);
        words.next() == Some(symbol) && words.next().map(|m| m.trim_matches(['[', ']'])) == Some(module)
    })
}

fn scan(sys: &dyn Sys, nodes: &NodeSet) -> Result<Vec<Holder>, String> {
    match sys.scan_holders(nodes) {
        Ok(s) if s.unreadable == 0 => Ok(s.holders),
        Ok(s) => Err(format!("Could not check whether {} running processes use the GPU.", s.unreadable)),
        Err(e) => Err(format!("Could not check which programs use the GPU: {e}.")),
    }
}

/// Name the program, and say what to do about the well-known ones.
fn describe(h: &Holder) -> String {
    let advice = match h.name.as_str() {
        _ if !h.pinned() => "",
        "kwin_wayland" => {
            " KWin loads NVIDIA's OpenGL and Vulkan drivers and cannot unload them. Set it up once to \
             use only Mesa: see \"KDE Plasma\" in docs/remove.md."
        }
        "gnome-shell" => " Tell GNOME Shell to ignore this GPU: see \"GNOME\" in docs/remove.md.",
        "Xorg" => " Xorg cannot release a GPU while it runs: see \"X11 sessions\" in docs/remove.md.",
        "nvidia-powerd" => " Run: systemctl stop nvidia-powerd",
        "nvidia-persiste" => " Run: systemctl stop nvidia-persistenced",
        _ => " Close it first.",
    };
    format!("{h}.{advice}")
}

fn choose_gpu(sys: &dyn Sys, requested: Option<&Bdf>) -> Result<Bdf, Error> {
    let gpus = pci::nvidia_gpus(sys);
    match (requested, gpus.as_slice()) {
        (Some(r), _) if gpus.contains(r) => Ok(r.clone()),
        (Some(r), _) => refuse(format!("{r} is not an NVIDIA GPU on the PCI bus.")),
        (None, [only]) => Ok(only.clone()),
        (None, []) => refuse("There is no NVIDIA GPU on the PCI bus."),
        (None, many) => {
            let list: Vec<String> = many.iter().map(|b| b.to_string()).collect();
            refuse(format!("There are several NVIDIA GPUs. Pick one with --device: {}.", list.join(", ")))
        }
    }
}

fn preflight_removal(sys: &dyn Sys, requested: Option<&Bdf>) -> Result<(Plan, Vec<Holder>), Error> {
    let gpu = choose_gpu(sys, requested)?;
    let plan = inspect(sys, &gpu);
    let mut why = hazards(sys, &plan);
    let holders = scan(sys, &plan.nodes).unwrap_or_else(|e| {
        why.push(e);
        vec![]
    });
    why.extend(holders.iter().filter(|h| h.pinned()).map(describe));
    if why.is_empty() { Ok((plan, holders)) } else { Err(Error::Refused(why)) }
}

/// Everything `remove` would check, without changing anything.
pub fn check_removal(sys: &dyn Sys, requested: Option<&Bdf>) -> Result<String, Error> {
    let now = status(sys);
    if now.visibility != Visibility::Available {
        return refuse(format!("{}.", now.detail));
    }
    let (plan, holders) = preflight_removal(sys, requested)?;
    let mut text = format!("{} ({}) can be removed from the PCI bus now.", now.model, plan.gpu);
    if !holders.is_empty() {
        text += "\nThese programs will be asked to let go of it first:";
        for h in &holders {
            text += &format!("\n- {}", describe(h));
        }
    }
    Ok(text)
}

// --------------------------------------------------------------------- block

/// Applications among the holders, one line per program.
fn apps(holders: &[Holder]) -> Vec<String> {
    let mut by_name: Vec<(&str, Vec<String>)> = Vec::new();
    for h in holders.iter().filter(|h| h.is_app()) {
        match by_name.iter_mut().find(|(n, _)| *n == h.name) {
            Some((_, pids)) => pids.push(h.pid.to_string()),
            None => by_name.push((&h.name, vec![h.pid.to_string()])),
        }
    }
    by_name.into_iter().map(|(name, pids)| format!("{name} (pid {})", pids.join(", "))).collect()
}

fn preflight_block(sys: &dyn Sys, requested: Option<&Bdf>, force: bool) -> Result<(Plan, Vec<String>), Error> {
    let gpu = choose_gpu(sys, requested)?;
    let mut plan = inspect(sys, &gpu);
    // The sound card is not worth blocking: it does not start the GPU, and
    // sound servers keep every card open.
    plan.nodes.0.retain(|n| !n.label.starts_with("/dev/snd/"));
    let mut why = needed(sys, &plan);
    if pci::nvidia_gpus(sys).len() > 1 {
        why.push(
            "There are several NVIDIA GPUs, and they share device nodes, so one cannot be blocked alone. \
             \"hidedgpu hide --remove\" can remove one."
                .into(),
        );
    }
    let except = sys.compositor_cgroups();
    if let Err(e) = sys.can_block(&plan.nodes, &except) {
        why.push(format!(
            "This system cannot block devices for applications ({e}). That needs systemd with cgroup v2. \
             \"hidedgpu hide --remove\" works without."
        ));
    }
    let holders = match scan(sys, &plan.nodes) {
        Ok(h) => h,
        Err(e) => {
            why.push(e);
            vec![]
        }
    };
    if !why.is_empty() {
        return Err(Error::Refused(why));
    }
    let apps = apps(&holders);
    if !apps.is_empty() && !force {
        return Err(Error::InUse(apps));
    }
    Ok((plan, except))
}

/// Everything `block` would check, without changing anything.
pub fn check_block(sys: &dyn Sys, requested: Option<&Bdf>) -> Result<String, Error> {
    let now = status(sys);
    if now.visibility != Visibility::Available {
        return refuse(format!("{}.", now.detail));
    }
    let (plan, except) = preflight_block(sys, requested, false)?;
    let mut text = format!("{} ({}) can be hidden now.", now.model, plan.gpu);
    for c in except {
        text += &format!("\nIt stays available to {}.", c.rsplit('/').next().unwrap_or(&c));
    }
    Ok(text)
}

/// Hide the GPU from applications, and leave it to the desktop. The GPU stays
/// on the bus, so nothing has to be released and nothing can get stuck.
pub fn block(sys: &dyn Sys, requested: Option<&Bdf>, force: bool) -> Result<String, Error> {
    let now = status(sys);
    match now.visibility {
        Visibility::Hidden => return Ok(format!("{} is already hidden.", now.model)),
        Visibility::Available => recover(sys),
        Visibility::Stuck => return Err(stuck(sys, now.gpu.as_ref())),
        Visibility::Degraded | Visibility::Absent => return refuse(format!("{}.", now.detail)),
    }
    let (plan, except) = preflight_block(sys, requested, force)?;
    let mut state = State {
        phase: Phase::Announced,
        blocked_except: Some(except.clone()),
        shielded: vec![],
        gpu: plan.gpu.clone(),
        model: now.model.clone(),
        bridge: None,
        had_drm: plan.had_drm,
        functions: vec![],
        announced: vec![],
    };
    if let Err(e) = state.save(sys) {
        return refuse(format!("Could not write {}: {e}.", crate::state::DIR));
    }
    let undo = |state: &State, error: Error| {
        unshield(sys, &state.shielded);
        if let Err(e) = sys.unblock() {
            return Err(Error::Failed(format!("{error}\nUndoing it failed, too: {e}. Run \"hidedgpu restore\".")));
        }
        State::clear(sys);
        Err(error)
    };
    if let Err(e) = sys.block(&plan.nodes, &except) {
        return undo(&state, Error::RolledBack(format!("The kernel did not accept the block: {e}.")));
    }

    // Believe it only if the kernel now denies this process, too, unless we
    // run somewhere that the block does not cover.
    let covered = sys.own_cgroup().is_some_and(|own| own.starts_with(USERS) && !except.contains(&own));
    if sys.block_attached() != Some(true) || covered && !sys.is_denied(&probe_paths(sys, &plan.gpu)) {
        return undo(&state, Error::RolledBack("The block had no effect.".into()));
    }
    // Nothing new can open it any more, so this look is final.
    if !force {
        match scan(sys, &plan.nodes) {
            Ok(h) if apps(&h).is_empty() => {}
            Ok(h) => return undo(&state, Error::InUse(apps(&h))),
            Err(e) => return undo(&state, Error::RolledBack(e)),
        }
    }
    // Recorded before anything is changed, so that a crash cannot lose it.
    state.shielded = pci::waking_files(sys, &plan.gpu)
        .into_iter()
        .filter_map(|f| Some((sys.mode(&f)?, f)))
        .filter(|(mode, _)| mode & 0o077 != 0)
        .collect();
    state.phase = Phase::Hidden;
    if let Err(e) = state.save(sys) {
        state.shielded.clear();
        return undo(&state, Error::RolledBack(format!("Could not write {}: {e}.", crate::state::DIR)));
    }
    let mut note = "";
    for (mode, file) in &state.shielded {
        if let Err(e) = sys.set_mode(file, mode & 0o700) {
            sys.log(&format!("warning: could not protect {file}: {e}"));
            note = " Hardware information tools may still wake it, because not all of its files could be protected.";
        }
    }
    let report = sleep_report(sys, &plan.gpu);
    Ok(format!("{} is now hidden from applications.{report}{note}", state.model))
}

fn unshield(sys: &dyn Sys, files: &[(u32, String)]) {
    for (mode, file) in files {
        if sys.exists(file)
            && let Err(e) = sys.set_mode(file, *mode)
        {
            sys.log(&format!("warning: could not reset the permissions of {file}: {e}"));
        }
    }
}

/// Without a record, give everyone what the owner has: the kernel's default
/// for all of these files.
fn default_modes(sys: &dyn Sys, gpu: &Bdf) -> Vec<(u32, String)> {
    pci::waking_files(sys, gpu)
        .into_iter()
        .filter_map(|f| {
            let owner = sys.mode(&f)?;
            let readable = owner & 0o500;
            Some((owner | readable >> 3 | readable >> 6, f))
        })
        .collect()
}

/// Say whether the GPU went to sleep instead of assuming it.
fn sleep_report(sys: &dyn Sys, gpu: &Bdf) -> String {
    let asleep = || pci::power_state(sys, gpu).is_some_and(|p| p == "D3cold");
    if wait_until(sys, SLEEP_TIMEOUT, asleep) {
        return " It is asleep (D3cold).".into();
    }
    let Some(power) = pci::power_state(sys, gpu) else {
        return String::new();
    };
    let fine_grained = sys
        .read(&format!("/proc/driver/nvidia/gpus/{gpu}/power"))
        .is_some_and(|t| t.contains("fine-grained"));
    if fine_grained {
        format!(" It is still awake ({power}): a connected display or something that was already open may be using it.")
    } else {
        format!(
            " It is still awake ({power}). Without fine-grained power management, it cannot sleep while the \
             desktop has it open. \"hidedgpu hide --remove\" may be able to switch it off."
        )
    }
}

// -------------------------------------------------------------------- remove

/// Announce nodes as gone, or as back. Writing to a uevent file makes the
/// kernel send the same event that real hotplugging would.
fn announce(sys: &dyn Sys, uevents: &[String], gone: bool) {
    for path in uevents {
        // Sound cards only count as initialised after a "change" event.
        let actions: &[&str] = match (gone, path.contains("/sound/")) {
            (true, _) => &["remove"],
            (false, false) => &["add"],
            (false, true) => &["add", "change"],
        };
        for action in actions {
            if let Err(e) = sys.write(path, action) {
                sys.log(&format!("warning: could not send \"{action}\" to {path}: {e}"));
            }
        }
    }
}

/// Undo whatever is left of a hide while the device itself is there.
fn recover(sys: &dyn Sys) {
    if let Some(s) = State::load(sys)
        && s.functions.iter().all(|f| pci::is_present(sys, &f.bdf) && !pci::is_being_removed(sys, &f.bdf))
    {
        if !s.announced.is_empty() && s.phase != Phase::Hidden {
            sys.log("Recovering from an interrupted operation");
            announce(sys, &s.announced, false);
        }
        unshield(sys, &s.shielded);
        State::clear(sys);
    }
}

/// Take the GPU off the PCI bus.
pub fn remove(sys: &dyn Sys, requested: Option<&Bdf>) -> Result<String, Error> {
    let now = status(sys);
    match now.visibility {
        Visibility::Hidden if now.blocked => {
            return refuse("The GPU is already hidden from applications. Run \"hidedgpu restore\" first.");
        }
        Visibility::Hidden => return Ok(format!("{} is already hidden.", now.model)),
        Visibility::Stuck => return Err(stuck(sys, now.gpu.as_ref())),
        Visibility::Absent => return refuse("There is no NVIDIA GPU on the PCI bus."),
        Visibility::Degraded if State::load(sys).is_some() => {
            return refuse(format!("{}. Run \"hidedgpu restore\" first.", now.detail));
        }
        Visibility::Available | Visibility::Degraded => recover(sys),
    }

    let (plan, holders) = preflight_removal(sys, requested)?;
    let mut state = State {
        phase: Phase::Announced,
        blocked_except: None,
        shielded: vec![],
        gpu: plan.gpu.clone(),
        model: pci::model(sys, &plan.gpu),
        bridge: pci::parent_bridge(sys, &plan.gpu),
        had_drm: plan.had_drm,
        functions: plan
            .functions
            .iter()
            .map(|f| SavedFunction {
                bdf: f.clone(),
                driver: pci::driver(sys, f),
                power_control: sys.read(&f.file("power/control")),
                d3cold_allowed: sys.read(&f.file("d3cold_allowed")),
            })
            .collect(),
        announced: if holders.is_empty() { vec![] } else { plan.announce.clone() },
    };
    let save = |s: &State| {
        s.save(sys).map_err(|e| format!("Could not write {}: {e}.", crate::state::DIR))
    };
    if let Err(e) = save(&state) {
        return refuse(e);
    }

    // From here until the device is removed, every exit must roll back.
    let roll_back = |state: &State, why: String| {
        announce(sys, &state.announced, false);
        State::clear(sys);
        Err(Error::RolledBack(why))
    };

    if !holders.is_empty() {
        for h in &holders {
            sys.log(&format!("Asking to release: {h}"));
        }
        announce(sys, &state.announced, true);
        let mut last = Ok(holders);
        let released = wait_until(sys, RELEASE_TIMEOUT, || {
            last = scan(sys, &plan.nodes);
            matches!(&last, Ok(h) if h.is_empty())
        });
        if !released {
            return roll_back(
                &state,
                match last {
                    Ok(h) => format!(
                        "These programs did not let go of it:\n- {}",
                        h.iter().map(describe).collect::<Vec<_>>().join("\n- ")
                    ),
                    Err(e) => e,
                },
            );
        }
    }

    state.phase = Phase::Removing;
    if let Err(e) = save(&state) {
        return roll_back(&state, e);
    }
    // Last look, as close to the removal as possible.
    match scan(sys, &plan.nodes) {
        Ok(h) if h.is_empty() => {}
        Ok(h) => return roll_back(&state, format!("It was just opened by {}", describe(&h[0]))),
        Err(e) => return roll_back(&state, e),
    }

    // Audio and USB functions first: they depend on the graphics function.
    for f in plan.functions.iter().rev() {
        sys.log(&format!("Removing {f}"));
        match sys.write_isolated(&f.file("remove"), "1", REMOVE_TIMEOUT) {
            Isolated::Done => {}
            Isolated::TimedOut => return Err(stuck(sys, Some(&plan.gpu))),
            Isolated::Failed(e) => {
                sys.log(&format!("Removing {f} failed: {e}"));
                let why = format!("Removing {f} failed: {e}.");
                return match restore(sys) {
                    Ok(_) => Err(Error::RolledBack(why)),
                    Err(r) => Err(Error::Failed(format!("{why} Undoing it failed, too: {r}"))),
                };
            }
        }
    }
    if !wait_until(sys, Duration::from_secs(5), || {
        plan.functions.iter().all(|f| !pci::is_present(sys, f))
    }) {
        return Err(Error::Failed(
            "The kernel accepted the removal, but the GPU is still on the PCI bus. \
             Run \"hidedgpu restore\"."
                .into(),
        ));
    }
    state.phase = Phase::Hidden;
    if let Err(e) = save(&state) {
        sys.log(&format!("warning: {e}"));
    }

    Ok(format!("{} is now hidden.{}", state.model, power_report(sys, state.bridge.as_ref())))
}

/// Without a driver only the PCIe port can switch the card off, so say whether
/// it did instead of assuming it.
fn power_report(sys: &dyn Sys, bridge: Option<&Bdf>) -> String {
    let Some(bridge) = bridge else {
        return " It is not behind a PCIe port that could power it off.".into();
    };
    wait_until(sys, Duration::from_secs(5), || {
        pci::power_state(sys, bridge).as_deref() == Some("D3cold")
    });
    match pci::power_state(sys, bridge).as_deref() {
        Some("D3cold") => " Its PCIe port is powered off.".into(),
        Some(p) => format!(
            " Warning: its PCIe port {bridge} is still in {p}, so the card may use more power than \
             when its driver manages it."
        ),
        None => " This kernel does not report whether its PCIe port is powered off.".into(),
    }
}

fn stuck(sys: &dyn Sys, gpu: Option<&Bdf>) -> Error {
    let holders = gpu
        .map(|g| inspect(sys, g).nodes)
        .and_then(|n| scan(sys, &n).ok())
        .unwrap_or_default();
    let mut text = "The kernel is waiting for a program to close the GPU. This cannot be cancelled, \
                    but it finishes by itself once the GPU is closed."
        .to_string();
    if !holders.is_empty() {
        text += " Close these programs:";
        for h in &holders {
            text += &format!("\n- {h}");
        }
    }
    text += "\nAfter that, \"hidedgpu restore\" brings the GPU back.";
    Error::Stuck(text)
}

// ------------------------------------------------------------------- restore

pub fn restore(sys: &dyn Sys) -> Result<String, Error> {
    let was_blocked = sys.block_attached() == Some(true);
    if was_blocked {
        if let Err(e) = sys.unblock() {
            return Err(Error::Failed(format!("Could not lift the block: {e}. Running restore again is safe.")));
        }
        if sys.block_attached() != Some(false) {
            return Err(Error::Failed("The kernel still blocks the GPU. Running restore again is safe.".into()));
        }
    }
    let now = status(sys);
    match now.visibility {
        Visibility::Available if was_blocked => {
            if let (None, Some(gpu)) = (State::load(sys), &now.gpu) {
                unshield(sys, &default_modes(sys, gpu));
            }
            recover(sys);
            return Ok(format!("{} is available again.", now.model));
        }
        Visibility::Available => {
            recover(sys);
            return Ok(format!("{} is already available.", now.model));
        }
        Visibility::Stuck => return Err(stuck(sys, now.gpu.as_ref())),
        _ => {}
    }

    let state = State::load(sys);
    // The port's files outlive a GPU that vanished while it was blocked.
    if let Some(s) = &state {
        unshield(sys, &s.shielded);
    }
    let bridges = match state.as_ref().and_then(|s| s.bridge.clone()) {
        Some(b) if pci::is_present(sys, &b) => vec![b],
        _ => pci::empty_bridges(sys),
    };

    // A port with nothing behind it goes to sleep. The kernel neither wakes it
    // for a rescan nor waits for its link, and would find nothing.
    let mut kept_awake = Vec::new();
    for b in &bridges {
        let file = b.file("power/control");
        if let Some(before) = sys.read(&file) {
            match sys.write(&file, "on") {
                Ok(()) => kept_awake.push((file, before)),
                Err(e) => sys.log(&format!("warning: could not wake PCIe port {b}: {e}")),
            }
        }
    }
    let result = bring_back(sys, state.as_ref(), &bridges);
    for (file, before) in kept_awake {
        if let Err(e) = sys.write(&file, &before) {
            sys.log(&format!("warning: could not reset {file}: {e}"));
        }
    }
    let gpu = result?;
    // Nodes that were announced as gone, but whose device was never removed.
    if let Some(s) = state.filter(|s| s.phase != Phase::Hidden) {
        let nodes: Vec<String> = s.announced.into_iter().filter(|p| sys.exists(p)).collect();
        announce(sys, &nodes, false);
    }
    State::clear(sys);
    Ok(format!("{} is available again.", pci::model(sys, &gpu)))
}

fn bring_back(sys: &dyn Sys, state: Option<&State>, bridges: &[Bdf]) -> Result<Bdf, Error> {
    let wanted: Vec<&Bdf> = state.iter().flat_map(|s| &s.functions).map(|f| &f.bdf).collect();
    let find = || match state {
        Some(s) if pci::is_present(sys, &s.gpu) => Some(s.gpu.clone()),
        _ => pci::nvidia_gpus(sys).into_iter().next(),
    };
    let complete = || find().is_some() && wanted.iter().all(|b| pci::is_present(sys, b));

    wait_until(sys, Duration::from_secs(3), || {
        bridges
            .iter()
            .all(|b| sys.read(&b.file("power/runtime_status")).is_none_or(|s| s == "active"))
    });
    // PCIe allows a device one second after power-on before it must answer.
    for (attempt, delay) in [300, 700, 1000, 2000, 3000].into_iter().enumerate() {
        if complete() {
            break;
        }
        sys.sleep(Duration::from_millis(delay));
        for path in rescan_files(sys, state, attempt) {
            sys.log(&format!("Rescanning: {path}"));
            match sys.write_isolated(&path, "1", RESCAN_TIMEOUT) {
                Isolated::Done => {}
                Isolated::Failed(e) => sys.log(&format!("Rescanning failed: {e}")),
                Isolated::TimedOut => {
                    return Err(Error::Stuck(
                        "The kernel has not finished scanning the PCI bus. Check \"journalctl -k\", and \
                         run \"hidedgpu restore\" again once it has."
                            .into(),
                    ));
                }
            }
        }
    }
    let Some(gpu) = find() else {
        return Err(Error::Failed(
            "The GPU did not come back after rescanning the PCI bus. Running \"hidedgpu restore\" again \
             is safe; \"journalctl -k\" may say more."
                .into(),
        ));
    };
    if !complete() {
        let missing: Vec<String> =
            wanted.iter().filter(|b| !pci::is_present(sys, b)).map(|b| b.to_string()).collect();
        return Err(Error::Failed(format!("Only part of the GPU came back. Missing: {}.", missing.join(", "))));
    }

    // The driver is still loaded, so the kernel normally attaches it at once.
    let attached = || pci::driver(sys, &gpu).is_some();
    if !wait_until(sys, Duration::from_secs(5), attached) {
        sys.log(&format!("Attaching the driver to {gpu}"));
        match sys.write_isolated("/sys/bus/pci/drivers_probe", &gpu.to_string(), RESCAN_TIMEOUT) {
            Isolated::TimedOut => {
                return Err(Error::Stuck("The kernel is still attaching the NVIDIA driver.".into()));
            }
            Isolated::Failed(e) => sys.log(&format!("Attaching the driver failed: {e}")),
            Isolated::Done => {}
        }
        wait_until(sys, Duration::from_secs(5), attached);
    }
    match pci::driver(sys, &gpu).as_deref() {
        Some("nvidia") => {}
        Some(other) => {
            return Err(Error::Failed(format!(
                "The GPU is back, but the \"{other}\" driver took it instead of \"nvidia\"."
            )));
        }
        None => {
            return Err(Error::Failed(
                "The GPU is back, but the NVIDIA driver did not attach to it. See \"journalctl -k\".".into(),
            ));
        }
    }
    if state.is_some_and(|s| s.had_drm)
        && !wait_until(sys, Duration::from_secs(10), || !drm_nodes(sys, &gpu).is_empty())
    {
        return Err(Error::Failed(
            "The GPU is back, but its /dev/dri nodes are missing, so it cannot render for the desktop.".into(),
        ));
    }

    // udev rules usually set these, but not on every distribution.
    for f in state.iter().flat_map(|s| &s.functions) {
        for (name, saved) in [("power/control", &f.power_control), ("d3cold_allowed", &f.d3cold_allowed)] {
            let file = f.bdf.file(name);
            if let Some(value) = saved
                && sys.read(&file).is_some_and(|v| v != *value)
                && let Err(e) = sys.write(&file, value)
            {
                sys.log(&format!("warning: could not set {file}: {e}"));
            }
        }
    }

    // Opening the node makes the driver start the GPU, which is the only real
    // proof that applications can use it.
    let minor = pci::nvidia_minor(sys, &gpu).unwrap_or(0);
    let node = format!("/dev/nvidia{minor}");
    if !sys.exists(&node) {
        sys.create_nvidia_node(minor);
    }
    match sys.open_isolated(&node, OPEN_TIMEOUT) {
        Isolated::Done => Ok(gpu),
        Isolated::Failed(e) => Err(Error::Failed(format!(
            "The GPU is back on the PCI bus, but the driver could not start it ({node}: {e}). \
             See \"journalctl -k\"."
        ))),
        Isolated::TimedOut => Err(Error::Stuck("The driver is still starting the GPU.".into())),
    }
}

/// Scan only below the GPU's own port at first; the whole bus if that fails.
fn rescan_files(sys: &dyn Sys, state: Option<&State>, attempt: usize) -> Vec<String> {
    let scoped = state.and_then(|s| {
        let bus = format!("{}/pci_bus/{}", s.bridge.as_ref()?.dir(), s.gpu.bus());
        // Some kernels around 5.4 called it bus_rescan.
        ["rescan", "bus_rescan"].iter().map(|n| format!("{bus}/{n}")).find(|p| sys.exists(p))
    });
    match scoped {
        Some(path) if attempt < 3 => vec![path],
        _ => vec!["/sys/bus/pci/rescan".into()],
    }
}
