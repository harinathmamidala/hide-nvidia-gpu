//! Runs hide and restore against a directory tree that reacts to writes the
//! way the kernel does, including the ways in which it goes wrong.

use hidedgpu::holders::{Holder, Kind, NodeSet, Scan};
use hidedgpu::ops::{self, Error};
use hidedgpu::pci::Bdf;
use hidedgpu::state::{Phase, State};
use hidedgpu::status::{Visibility, status};
use hidedgpu::sys::{Isolated, Sys};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

const PORT: &str = "/sys/devices/pci0000:00/0000:00:01.0";
const GPU: &str = "0000:01:00.0";
const AUDIO: &str = "0000:01:00.1";
const KWIN: &str = "/user.slice/user-1000.slice/user@1000.service/session.slice/plasma-kwin_wayland.service";
const APP: &str = "/user.slice/user-1000.slice/user@1000.service/app.slice/app-x.scope";

struct Sim {
    root: PathBuf,
    holders: RefCell<Vec<Holder>>,
    unreadable: Cell<usize>,
    /// Programs close announced nodes when told to.
    polite: Cell<bool>,
    /// How long the port must be awake before the GPU answers a rescan.
    link_delay: Cell<Duration>,
    awake_for: Cell<Duration>,
    driver_attaches: Cell<bool>,
    gpu_starts: Cell<bool>,
    /// Removing this function fails with EIO.
    remove_fails: RefCell<Option<String>>,
    /// This program opens the GPU while the audio function is being removed.
    late_opener: RefCell<Option<Holder>>,
    writes: RefCell<Vec<String>>,
    /// cgroups that the block in place exempts; `None` without a block.
    block: RefCell<Option<Vec<String>>>,
    can_block: Cell<bool>,
    /// The kernel accepts the block, but it does nothing.
    block_is_dud: Cell<bool>,
    /// This program opens the GPU just before the block takes effect.
    racer: RefCell<Option<Holder>>,
    own_cgroup: RefCell<String>,
    root_user: Cell<bool>,
}

impl Drop for Sim {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn holder(name: &str, kind: Kind, node: &str) -> Holder {
    let cgroup = if name == "kwin_wayland" { KWIN } else { APP };
    Holder { pid: 42, name: name.into(), cgroup: cgroup.into(), nodes: [(kind, node.to_string())].into() }
}

impl Sim {
    fn new() -> Sim {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("hidedgpu-test-{}-{n}", std::process::id()));
        let s = Sim {
            root,
            holders: vec![].into(),
            unreadable: 0.into(),
            polite: true.into(),
            link_delay: Duration::from_millis(250).into(),
            awake_for: Duration::ZERO.into(),
            driver_attaches: true.into(),
            gpu_starts: true.into(),
            remove_fails: None.into(),
            late_opener: None.into(),
            writes: vec![].into(),
            block: None.into(),
            can_block: true.into(),
            block_is_dud: false.into(),
            racer: None.into(),
            own_cgroup: APP.to_string().into(),
            root_user: true.into(),
        };
        fs::create_dir_all(s.path("/sys/bus/pci/devices")).unwrap();
        s.device(PORT, "0x060400", "0x8086", "pcieport");
        s.put(&format!("{PORT}/pci_bus/0000:01/rescan"), "");
        s.put(&format!("{PORT}/power/runtime_status"), "active");
        let igpu = "/sys/devices/pci0000:00/0000:00:02.0";
        s.device(igpu, "0x030000", "0x8086", "i915");
        s.put(&format!("{igpu}/boot_vga"), "1");
        s.put(&format!("{igpu}/drm/card1/dev"), "226:1");
        s.put("/sys/bus/pci/rescan", "");
        s.put("/sys/bus/pci/drivers_probe", "");
        s.put("/sys/module/nvidia/version", "620.85.02");
        s.put("/sys/module/nvidia_drm/refcnt", "0");
        s.put("/proc/kallsyms", "0000000000000000 t nv_drm_remove\t[nvidia_drm]");
        s.put("/proc/devices", "195 nvidia\n235 nvidia-uvm");
        s.put("/proc/asound/card1/pcm3p/sub0/status", "closed");
        s.put("/dev/nvidia0", "");
        s.put("/proc/bus/pci/01/00.0", "");
        s.put("/proc/asound/card1/codec#2", "");
        s.plug();
        s
    }

    fn put(&self, path: &str, text: &str) {
        let p = self.path(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn device(&self, dir: &str, class: &str, vendor: &str, driver: &str) {
        let name = dir.rsplit('/').next().unwrap();
        for (file, text) in [
            ("class", class),
            ("vendor", vendor),
            ("power/control", "auto"),
            ("power_state", "D0"),
            ("d3cold_allowed", "1"),
            ("remove", ""),
            ("config", ""),
            ("current_link_speed", "8.0 GT/s PCIe"),
            ("max_link_speed", "16.0 GT/s PCIe"),
            ("max_link_width", "16"),
            ("resource1_resize", ""),
        ] {
            self.put(&format!("{dir}/{file}"), text);
        }
        if !driver.is_empty() {
            symlink(format!("/drivers/{driver}"), self.path(&format!("{dir}/driver"))).unwrap();
        }
        let link = self.path(&format!("/sys/bus/pci/devices/{name}"));
        let _ = fs::remove_file(&link);
        symlink(self.path(dir), link).unwrap();
    }

    /// Create whichever GPU functions are missing, as a rescan does.
    fn plug(&self) {
        let attach = self.driver_attaches.get();
        let driver = |d| if attach { d } else { "" };
        let gpu = format!("{PORT}/{GPU}");
        if !self.exists(&gpu) {
            self.device(&gpu, "0x030000", "0x10de", driver("nvidia"));
            self.put(&format!("{gpu}/boot_vga"), "0");
            if attach {
                self.put(&format!("{gpu}/drm/card0/dev"), "226:0");
                self.put(&format!("{gpu}/drm/card0/uevent"), "");
                self.put(&format!("{gpu}/drm/card0/card0-HDMI-A-1/status"), "disconnected");
                self.put(&format!("{gpu}/drm/renderD129/dev"), "226:129");
                self.put(&format!("{gpu}/drm/renderD129/uevent"), "");
                self.put(&format!("{gpu}/i2c-5/i2c-dev/i2c-5/dev"), "89:5");
            }
            self.put(
                &format!("/proc/driver/nvidia/gpus/{GPU}/information"),
                "Model: \t\t NVIDIA GeForce GTX 1650\nDevice Minor: \t 0",
            );
        }
        let audio = format!("{PORT}/{AUDIO}");
        if !self.exists(&audio) {
            self.device(&audio, "0x040300", "0x10de", driver("snd_hda_intel"));
            self.put(&format!("{audio}/sound/card1/uevent"), "");
            self.put(&format!("{audio}/sound/card1/controlC1/dev"), "116:7");
            self.put(&format!("{audio}/hdaudioC1D0/widgets/07/pin_cfg"), "");
        }
    }

    fn unplug(&self, name: &str) {
        fs::remove_dir_all(self.path(&format!("{PORT}/{name}"))).unwrap();
        fs::remove_file(self.path(&format!("/sys/bus/pci/devices/{name}"))).unwrap();
        self.settle_port();
    }

    /// Runtime power management of the port.
    fn settle_port(&self) {
        let empty = !self.exists(&format!("{PORT}/{GPU}")) && !self.exists(&format!("{PORT}/{AUDIO}"));
        let asleep = empty && self.read(&format!("{PORT}/power/control")).unwrap() == "auto";
        let (status, state) = if asleep { ("suspended", "D3cold") } else { ("active", "D0") };
        if asleep {
            self.awake_for.set(Duration::ZERO);
        }
        self.put(&format!("{PORT}/power/runtime_status"), status);
        self.put(&format!("{PORT}/power_state"), state);
    }

    fn wrote(&self, needle: &str) -> bool {
        self.writes.borrow().iter().any(|w| w.contains(needle))
    }
    fn see(&self) -> Visibility {
        status(self).visibility
    }
    fn port_control(&self) -> String {
        self.read(&format!("{PORT}/power/control")).unwrap()
    }
    fn refused(&self, needle: &str) {
        match ops::remove(self, None) {
            Err(Error::Refused(why)) => {
                assert!(why.iter().any(|w| w.contains(needle)), "{needle:?} not in {why:?}")
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert_eq!(self.see(), Visibility::Available);
        assert!(self.writes.borrow().is_empty(), "a refusal must not touch anything");
        assert!(State::load(self).is_none());
    }
}

impl Sys for Sim {
    fn root(&self) -> &Path {
        &self.root
    }
    fn write(&self, path: &str, value: &str) -> io::Result<()> {
        let real = self.path(path).canonicalize()?;
        self.writes.borrow_mut().push(format!("{path}={value}"));
        fs::write(&real, value)?;
        if path.ends_with("/uevent") && value == "remove" && self.polite.get() {
            self.holders.borrow_mut().retain(|h| h.pinned());
        }
        if real == self.path(&format!("{PORT}/power/control")) {
            self.settle_port();
        }
        Ok(())
    }
    fn write_isolated(&self, path: &str, value: &str, _: Duration) -> Isolated {
        if !self.exists(path) {
            return Isolated::Failed(io::ErrorKind::NotFound.into());
        }
        self.writes.borrow_mut().push(format!("{path}={value}"));
        if let Some(dir) = path.strip_suffix("/remove") {
            let name = dir.rsplit('/').next().unwrap();
            if self.remove_fails.borrow().as_deref() == Some(name) {
                return Isolated::Failed(io::Error::from_raw_os_error(libc::EIO));
            }
            if name == GPU && !self.holders.borrow().is_empty() {
                // What nv_pci_remove() does: wait, half-removed, forever.
                fs::remove_file(self.path(path)).unwrap();
                return Isolated::TimedOut;
            }
            self.unplug(name);
            self.holders.borrow_mut().extend(self.late_opener.borrow_mut().take());
        } else if path.ends_with("/rescan") {
            // An unpowered or still-training link answers nothing.
            let awake = self.read(&format!("{PORT}/power_state")).unwrap() == "D0";
            if awake && self.awake_for.get() >= self.link_delay.get() {
                self.plug();
            }
        }
        Isolated::Done
    }
    fn open_isolated(&self, _: &str, _: Duration) -> Isolated {
        if self.gpu_starts.get() {
            Isolated::Done
        } else {
            Isolated::Failed(io::Error::from_raw_os_error(libc::EIO))
        }
    }
    fn scan_holders(&self, _: &NodeSet) -> io::Result<Scan> {
        Ok(Scan { holders: self.holders.borrow().clone(), unreadable: self.unreadable.get() })
    }
    fn compositor_cgroups(&self) -> Vec<String> {
        vec![KWIN.into()]
    }
    fn own_cgroup(&self) -> Option<String> {
        Some(self.own_cgroup.borrow().clone())
    }
    fn block(&self, nodes: &NodeSet, except: &[String]) -> io::Result<()> {
        assert!(!nodes.0.iter().any(|n| n.major == 116), "sound must keep working");
        assert!([195, 226, 89].iter().all(|m| nodes.0.iter().any(|n| n.major == *m)));
        self.holders.borrow_mut().extend(self.racer.borrow_mut().take());
        *self.block.borrow_mut() = Some(except.to_vec());
        Ok(())
    }
    fn can_block(&self, _: &NodeSet, _: &[String]) -> io::Result<()> {
        if self.can_block.get() { Ok(()) } else { Err(io::Error::from_raw_os_error(libc::EINVAL)) }
    }
    fn unblock(&self) -> io::Result<()> {
        *self.block.borrow_mut() = None;
        Ok(())
    }
    fn block_attached(&self) -> Option<bool> {
        self.root_user.get().then(|| self.block.borrow().is_some())
    }
    fn is_denied(&self, paths: &[String]) -> bool {
        assert!(!paths.is_empty());
        let own = self.own_cgroup.borrow();
        !self.block_is_dud.get()
            && own.starts_with("/user.slice")
            && self.block.borrow().as_ref().is_some_and(|except| !except.contains(&own))
    }
    fn create_nvidia_node(&self, _: u32) {}
    fn sleep(&self, d: Duration) {
        self.awake_for.set(self.awake_for.get() + d);
    }
    fn log(&self, _: &str) {}
}

#[test]
fn hides_and_restores_repeatedly() {
    let s = Sim::new();
    for _ in 0..3 {
        assert_eq!(s.see(), Visibility::Available);
        let m = ops::remove(&s, None).unwrap();
        assert!(m.contains("powered off"), "{m}");
        assert_eq!(s.see(), Visibility::Hidden);
        assert!(!s.exists(&format!("{PORT}/{AUDIO}")), "HDMI audio must go, too");

        ops::restore(&s).unwrap();
        assert_eq!(s.see(), Visibility::Available);
        assert!(s.exists(&format!("{PORT}/{AUDIO}")));
        assert_eq!(s.port_control(), "auto", "the port must be allowed to sleep again");
        assert!(State::load(&s).is_none());
    }
}

#[test]
fn both_operations_are_idempotent() {
    let s = Sim::new();
    assert!(ops::restore(&s).unwrap().contains("already available"));
    ops::remove(&s, None).unwrap();
    assert!(ops::remove(&s, None).unwrap().contains("already hidden"));
}

#[test]
fn audio_is_removed_before_graphics() {
    let s = Sim::new();
    ops::remove(&s, None).unwrap();
    let writes = s.writes.borrow();
    let at = |n: &str| writes.iter().position(|w| w.contains(&format!("{n}/remove"))).unwrap();
    assert!(at(AUDIO) < at(GPU));
}

#[test]
fn refuses_while_a_program_uses_the_gpu() {
    let s = Sim::new();
    s.holders.replace(vec![holder("blender", Kind::Pinned, "/dev/nvidia*")]);
    s.refused("blender (pid 42)");
}

#[test]
fn a_busy_program_does_not_disturb_the_desktop() {
    let s = Sim::new();
    s.holders.replace(vec![
        holder("kwin_wayland", Kind::Announced, "/dev/dri/card0"),
        holder("blender", Kind::Pinned, "/dev/nvidia*"),
    ]);
    s.refused("blender");
}

#[test]
fn refuses_what_it_cannot_verify() {
    let s = Sim::new();
    s.unreadable.set(1);
    s.refused("Could not check");
}

#[test]
fn refuses_each_hazard() {
    let gpu = format!("{PORT}/{GPU}");
    let cases: [(&str, &str, &str); 5] = [
        (&format!("{gpu}/boot_vga"), "1", "primary GPU"),
        (&format!("{gpu}/drm/card0/card0-HDMI-A-1/status"), "connected", "HDMI-A-1"),
        ("/proc/kallsyms", "0000000000000000 t nv_drm_probe\t[nvidia_drm]", "580.119"),
        ("/proc/asound/card1/pcm3p/sub0/status", "state: RUNNING", "Sound is playing"),
        (&format!("{gpu}/usb3/3-1/product"), "USB Keyboard", "USB Keyboard"),
    ];
    for (file, text, expected) in cases {
        let s = Sim::new();
        s.put(file, text);
        s.refused(expected);
    }
}

#[test]
fn refuses_without_another_gpu() {
    let s = Sim::new();
    fs::remove_file(s.path("/sys/bus/pci/devices/0000:00:02.0")).unwrap();
    s.refused("no other working GPU");
}

#[test]
fn refuses_other_drivers() {
    let s = Sim::new();
    let link = s.path(&format!("{PORT}/{GPU}/driver"));
    fs::remove_file(&link).unwrap();
    symlink("/drivers/nouveau", link).unwrap();
    assert!(matches!(ops::remove(&s, None), Err(Error::Refused(w)) if w[0].contains("nouveau")));
}

#[test]
fn desktop_is_asked_to_let_go_first() {
    let s = Sim::new();
    s.holders.replace(vec![holder("kwin_wayland", Kind::Announced, "/dev/dri/card0")]);
    ops::remove(&s, None).unwrap();
    assert!(s.wrote("card0/uevent=remove") && s.wrote("renderD129/uevent=remove"));
    assert_eq!(s.see(), Visibility::Hidden);
}

#[test]
fn rolls_back_when_the_desktop_keeps_it() {
    let s = Sim::new();
    s.polite.set(false);
    s.holders.replace(vec![holder("somewm", Kind::Announced, "/dev/dri/card0")]);
    match ops::remove(&s, None) {
        Err(Error::RolledBack(m)) => assert!(m.contains("somewm"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(s.wrote("card0/uevent=add") && s.wrote("card1/uevent=change"));
    assert!(!s.wrote("/remove=1"), "must not reach the removal");
    assert_eq!(s.see(), Visibility::Available);
    assert!(State::load(&s).is_none());
}

#[test]
fn reports_a_blocked_removal_and_recovers_from_it() {
    let s = Sim::new();
    s.late_opener.replace(Some(holder("latecomer", Kind::Pinned, "/dev/nvidia*")));
    match ops::remove(&s, None) {
        Err(Error::Stuck(m)) => assert!(m.contains("latecomer"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(s.see(), Visibility::Stuck);
    assert!(matches!(ops::restore(&s), Err(Error::Stuck(_))));

    // The program exits, and the kernel finishes what it started.
    s.holders.borrow_mut().clear();
    s.unplug(GPU);
    assert_eq!(s.see(), Visibility::Hidden);
    ops::restore(&s).unwrap();
    assert_eq!(s.see(), Visibility::Available);
}

#[test]
fn puts_everything_back_when_removal_fails_halfway() {
    let s = Sim::new();
    s.holders.replace(vec![holder("kwin_wayland", Kind::Announced, "/dev/dri/card0")]);
    s.remove_fails.replace(Some(GPU.into()));
    assert!(matches!(ops::remove(&s, None), Err(Error::RolledBack(_))));
    assert_eq!(s.see(), Visibility::Available);
    assert!(s.exists(&format!("{PORT}/{AUDIO}")), "audio was already removed and must return");
    assert!(s.wrote("card0/uevent=add"), "the desktop must be told the GPU is still there");
}

#[test]
fn restore_waits_for_a_slow_link() {
    let s = Sim::new();
    ops::remove(&s, None).unwrap();
    s.link_delay.set(Duration::from_millis(3500));
    ops::restore(&s).unwrap();
    assert_eq!(s.see(), Visibility::Available);
}

#[test]
fn restore_failure_is_reported_and_can_be_retried() {
    let s = Sim::new();
    ops::remove(&s, None).unwrap();
    s.link_delay.set(Duration::MAX);
    assert!(matches!(ops::restore(&s), Err(Error::Failed(_))));
    assert_eq!(s.see(), Visibility::Hidden);
    assert_eq!(s.port_control(), "auto", "cleaned up even after a failure");
    s.link_delay.set(Duration::ZERO);
    ops::restore(&s).unwrap();
    assert_eq!(s.see(), Visibility::Available);
}

#[test]
fn restore_does_not_claim_success_without_a_working_gpu() {
    let s = Sim::new();
    ops::remove(&s, None).unwrap();
    s.driver_attaches.set(false);
    assert!(matches!(ops::restore(&s), Err(Error::Failed(m)) if m.contains("did not attach")));
    assert_eq!(s.see(), Visibility::Degraded);

    let s = Sim::new();
    ops::remove(&s, None).unwrap();
    s.gpu_starts.set(false);
    assert!(matches!(ops::restore(&s), Err(Error::Failed(m)) if m.contains("could not start")));
}

#[test]
fn restores_without_any_saved_state() {
    let s = Sim::new();
    ops::remove(&s, None).unwrap();
    State::clear(&s);
    assert_eq!(s.see(), Visibility::Absent);
    ops::restore(&s).unwrap();
    assert_eq!(s.see(), Visibility::Available);
}

#[test]
fn a_gpu_that_came_back_by_itself_counts_as_available() {
    let s = Sim::new();
    ops::remove(&s, None).unwrap();
    s.plug();
    assert_eq!(s.see(), Visibility::Available);
    ops::remove(&s, None).unwrap();
    assert_eq!(s.see(), Visibility::Hidden);
}

#[test]
fn recovers_from_a_crash_after_announcing() {
    let s = Sim::new();
    ops::remove(&s, None).unwrap();
    let mut state = State::load(&s).unwrap();
    ops::restore(&s).unwrap();
    state.phase = Phase::Announced;
    state.announced = vec![format!("/sys/bus/pci/devices/{GPU}/drm/card0/uevent")];
    state.save(&s).unwrap();
    s.writes.borrow_mut().clear();

    ops::restore(&s).unwrap();
    assert!(s.wrote("card0/uevent=add"));
    assert!(State::load(&s).is_none());
}

#[test]
fn check_changes_nothing() {
    let s = Sim::new();
    assert!(ops::check_removal(&s, None).unwrap().contains("can be removed"));
    let text = ops::check_block(&s, None).unwrap();
    assert!(text.contains("can be hidden") && text.contains("plasma-kwin_wayland.service"), "{text}");
    assert!(s.block.borrow().is_none());
    assert!(ops::check_removal(&s, Bdf::parse("0000:00:02.0").as_ref()).is_err(), "the Intel GPU is off limits");
    assert!(s.writes.borrow().is_empty());
}

// ------------------------------------------------------------------ blocking

fn kwin() -> Holder {
    holder("kwin_wayland", Kind::Pinned, "/dev/nvidia*")
}

#[test]
fn blocks_and_unblocks_while_kwin_keeps_the_gpu() {
    let s = Sim::new();
    s.holders.replace(vec![kwin()]);
    for _ in 0..3 {
        ops::block(&s, None, false).unwrap();
        assert_eq!(s.block.borrow().as_deref(), Some(&[KWIN.to_string()][..]));
        let now = status(&s);
        assert!(now.visibility == Visibility::Hidden && now.blocked);
        assert!(s.exists("/run/hidedgpu/hidden"), "applets watch this file");
        assert!(ops::block(&s, None, false).unwrap().contains("already hidden"));

        assert!(ops::restore(&s).unwrap().contains("available again"));
        assert_eq!(s.see(), Visibility::Available);
        assert!(State::load(&s).is_none() && !s.exists("/run/hidedgpu/hidden"));
    }
    assert!(s.writes.borrow().is_empty(), "blocking must not touch the PCI bus");
}

#[test]
fn blocking_asks_to_close_applications_first() {
    let s = Sim::new();
    let mut second = holder("chrome", Kind::Announced, "/dev/dri/renderD129");
    second.pid = 43;
    s.holders.replace(vec![kwin(), holder("chrome", Kind::Pinned, "/dev/nvidia*"), second]);
    match ops::block(&s, None, false) {
        Err(Error::InUse(apps)) => assert_eq!(apps, ["chrome (pid 42, 43)"], "and not KWin"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(ops::check_block(&s, None), Err(Error::InUse(_))));
    assert_eq!(s.see(), Visibility::Available);
    assert!(s.block.borrow().is_none() && State::load(&s).is_none());

    ops::block(&s, None, true).unwrap();
    assert_eq!(s.see(), Visibility::Hidden, "--force hides it all the same");
}

#[test]
fn blocking_notices_an_application_that_slips_in() {
    let s = Sim::new();
    s.racer.replace(Some(holder("latecomer", Kind::Pinned, "/dev/nvidia*")));
    assert!(matches!(ops::block(&s, None, false), Err(Error::InUse(a)) if a[0].contains("latecomer")));
    assert_eq!(s.see(), Visibility::Available);
    assert!(s.block.borrow().is_none() && State::load(&s).is_none());
}

#[test]
fn a_block_without_effect_is_not_a_success() {
    let s = Sim::new();
    s.block_is_dud.set(true);
    assert!(matches!(ops::block(&s, None, false), Err(Error::RolledBack(_))));
    assert!(s.block.borrow().is_none());
}

#[test]
fn blocking_works_with_a_connected_display_and_old_drivers() {
    let s = Sim::new();
    s.put(&format!("{PORT}/{GPU}/drm/card0/card0-HDMI-A-1/status"), "connected");
    s.put("/proc/kallsyms", "");
    ops::block(&s, None, false).unwrap();
}

#[test]
fn blocking_refuses_when_applications_need_the_gpu() {
    let s = Sim::new();
    s.put(&format!("{PORT}/{GPU}/boot_vga"), "1");
    assert!(matches!(ops::block(&s, None, false), Err(Error::Refused(w)) if w[0].contains("primary")));
    let s = Sim::new();
    s.can_block.set(false);
    assert!(matches!(ops::block(&s, None, false), Err(Error::Refused(w)) if w[0].contains("--remove")));
    assert!(s.block.borrow().is_none());
}

#[test]
fn status_is_right_wherever_it_is_asked() {
    let s = Sim::new();
    ops::block(&s, None, false).unwrap();
    s.root_user.set(false);
    // An application, the compositor itself (as on GNOME), a system service.
    for cgroup in [APP, KWIN, "/system.slice/some.service"] {
        s.own_cgroup.replace(cgroup.into());
        assert_eq!(s.see(), Visibility::Hidden, "{cgroup}");
    }
    // If the block vanished, an application notices despite the record.
    s.block.replace(None);
    s.own_cgroup.replace(APP.into());
    assert_eq!(s.see(), Visibility::Available);
}

#[test]
fn a_lost_record_does_not_hide_the_block() {
    let s = Sim::new();
    ops::block(&s, None, false).unwrap();
    State::clear(&s);
    assert_eq!(s.see(), Visibility::Hidden);
    ops::restore(&s).unwrap();
    assert_eq!(s.see(), Visibility::Available);
}

#[test]
fn says_whether_the_gpu_sleeps() {
    let s = Sim::new();
    let awake = ops::block(&s, None, false).unwrap();
    assert!(awake.contains("still awake (D0)") && awake.contains("--remove"), "{awake}");
    ops::restore(&s).unwrap();
    s.put(&format!("{PORT}/{GPU}/power_state"), "D3cold");
    assert!(ops::block(&s, None, false).unwrap().contains("asleep"));
}

#[test]
fn removal_wants_the_block_lifted_first() {
    let s = Sim::new();
    ops::block(&s, None, false).unwrap();
    assert!(matches!(ops::remove(&s, None), Err(Error::Refused(_))));
    assert!(s.writes.borrow().is_empty());
}

#[test]
fn blocking_protects_the_files_that_wake_the_gpu() {
    let s = Sim::new();
    let gpu = format!("{PORT}/{GPU}");
    let audio = format!("{PORT}/{AUDIO}");
    let protected = [
        format!("{gpu}/config"),
        format!("{gpu}/current_link_speed"),
        format!("{gpu}/max_link_speed"),
        format!("{gpu}/max_link_width"),
        format!("{gpu}/resource1_resize"),
        format!("{audio}/config"),
        format!("{audio}/hdaudioC1D0/widgets"),
        format!("{PORT}/config"),
        "/proc/bus/pci/01/00.0".into(),
        "/proc/asound/card1/codec#2".into(),
    ];
    let open = ["class", "vendor", "power_state"].map(|f| format!("{gpu}/{f}"));
    let other = "/sys/devices/pci0000:00/0000:00:02.0/config";
    let link = format!("{gpu}/current_link_speed");
    s.set_mode(&link, 0o444).unwrap();
    let hardened = format!("{audio}/current_link_speed");
    s.set_mode(&hardened, 0o400).unwrap();
    let modes = |files: &[String]| files.iter().map(|f| s.mode(f).unwrap()).collect::<Vec<_>>();
    let before = modes(&protected);

    for lose_the_record in [false, true] {
        ops::block(&s, None, false).unwrap();
        assert!(modes(&protected).iter().all(|m| m & 0o077 == 0 && m & 0o400 != 0));
        assert!(modes(&open).iter().all(|m| m & 0o004 != 0), "names and power state stay readable");
        assert!(s.mode(other).unwrap() & 0o004 != 0, "the Intel GPU is not touched");
        if lose_the_record {
            State::clear(&s);
        }
        ops::restore(&s).unwrap();
        assert_eq!(modes(&protected), before);
        if !lose_the_record {
            assert_eq!(s.mode(&hardened), Some(0o400), "what was private stays private");
        }
    }
}

#[test]
fn an_interrupted_block_is_cleaned_up() {
    let s = Sim::new();
    ops::block(&s, None, false).unwrap();
    s.block.replace(None); // as if the filter was detached by someone else
    let config = format!("{PORT}/{GPU}/config");
    assert_eq!(s.mode(&config).unwrap() & 0o077, 0);
    ops::restore(&s).unwrap();
    assert!(s.mode(&config).unwrap() & 0o004 != 0);
    assert!(State::load(&s).is_none());
}

#[test]
fn a_gpu_that_vanished_while_blocked_leaves_nothing_protected() {
    let s = Sim::new();
    ops::block(&s, None, false).unwrap();
    let port = format!("{PORT}/config");
    assert_eq!(s.mode(&port).unwrap() & 0o077, 0);
    s.unplug(AUDIO);
    s.unplug(GPU);
    ops::restore(&s).unwrap();
    assert_eq!(s.see(), Visibility::Available);
    assert!(s.mode(&port).unwrap() & 0o004 != 0);
}
