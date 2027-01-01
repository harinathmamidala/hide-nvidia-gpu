//! What to put back when restoring, kept in /run so that it dies with the boot.
//!
//! This is never used to decide whether the GPU is hidden. sysfs decides that;
//! these are notes about a device that sysfs can no longer describe.

use crate::pci::Bdf;
use crate::sys::Sys;
use std::fs;
use std::io;

pub const DIR: &str = "/run/hidedgpu";
const FILE: &str = "/run/hidedgpu/state";
/// Exists only while the GPU is hidden. Applets watch for it instead of polling.
const MARKER: &str = "/run/hidedgpu/hidden";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// udev was told the GPU is gone, but it is still on the bus.
    Announced,
    Removing,
    Hidden,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedFunction {
    pub bdf: Bdf,
    pub driver: Option<String>,
    /// Original power/control: "auto" or "on".
    pub power_control: Option<String>,
    pub d3cold_allowed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub phase: Phase,
    /// Set if the GPU is blocked rather than removed: cgroups that may still
    /// open it.
    pub blocked_except: Option<Vec<String>>,
    /// Files that were made private to root, with their original permissions.
    pub shielded: Vec<(u32, String)>,
    pub gpu: Bdf,
    pub model: String,
    pub bridge: Option<Bdf>,
    /// The GPU had DRM nodes, so it should have them again.
    pub had_drm: bool,
    pub functions: Vec<SavedFunction>,
    /// uevent files that were sent "remove" and may need "add" again.
    pub announced: Vec<String>,
}

fn or_dash(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or("-")
}

fn from_dash(v: &str) -> Option<String> {
    (v != "-").then(|| v.to_string())
}

impl State {
    pub fn to_text(&self) -> String {
        let phase = match self.phase {
            Phase::Announced => "announced",
            Phase::Removing => "removing",
            Phase::Hidden => "hidden",
        };
        let mut t = format!("phase {phase}\ngpu {}\nmodel {}\n", self.gpu, self.model);
        if let Some(b) = &self.bridge {
            t += &format!("bridge {b}\n");
        }
        if self.had_drm {
            t += "drm yes\n";
        }
        if let Some(cgroups) = &self.blocked_except {
            t += "blocked yes\n";
            for c in cgroups {
                t += &format!("except {c}\n");
            }
        }
        for f in &self.functions {
            t += &format!(
                "function {} {} {} {}\n",
                f.bdf,
                or_dash(&f.driver),
                or_dash(&f.power_control),
                or_dash(&f.d3cold_allowed)
            );
        }
        for (mode, path) in &self.shielded {
            t += &format!("shielded {mode:o} {path}\n");
        }
        for a in &self.announced {
            t += &format!("announced {a}\n");
        }
        t
    }

    pub fn from_text(text: &str) -> Option<State> {
        let (mut phase, mut gpu, mut model, mut bridge) = (None, None, String::new(), None);
        let (mut had_drm, mut functions, mut announced) = (false, vec![], vec![]);
        let mut blocked_except: Option<Vec<String>> = None;
        let mut shielded = vec![];
        for line in text.lines() {
            let (key, value) = line.split_once(' ')?;
            match key {
                "phase" => {
                    phase = Some(match value {
                        "announced" => Phase::Announced,
                        "removing" => Phase::Removing,
                        "hidden" => Phase::Hidden,
                        _ => return None,
                    })
                }
                "gpu" => gpu = Some(Bdf::parse(value)?),
                "model" => model = value.to_string(),
                "bridge" => bridge = Some(Bdf::parse(value)?),
                "drm" => had_drm = value == "yes",
                "blocked" => blocked_except = Some(vec![]),
                "except" => blocked_except.as_mut()?.push(value.to_string()),
                "function" => {
                    let p: Vec<&str> = value.split(' ').collect();
                    let [bdf, driver, power, d3cold] = p[..] else {
                        return None;
                    };
                    functions.push(SavedFunction {
                        bdf: Bdf::parse(bdf)?,
                        driver: from_dash(driver),
                        power_control: from_dash(power),
                        d3cold_allowed: from_dash(d3cold),
                    });
                }
                "shielded" => {
                    let (mode, path) = value.split_once(' ')?;
                    shielded.push((u32::from_str_radix(mode, 8).ok()?, path.to_string()));
                }
                "announced" => announced.push(value.to_string()),
                _ => {} // written by a newer version
            }
        }
        Some(State { phase: phase?, blocked_except, shielded, gpu: gpu?, model, bridge, had_drm, functions, announced })
    }

    pub fn load(sys: &dyn Sys) -> Option<State> {
        State::from_text(&sys.read(FILE)?)
    }

    /// Replaces the file atomically, so a crash leaves the old or the new one.
    pub fn save(&self, sys: &dyn Sys) -> io::Result<()> {
        fs::create_dir_all(sys.path(DIR))?;
        let tmp = sys.path(&format!("{FILE}.tmp"));
        fs::write(&tmp, self.to_text())?;
        fs::rename(tmp, sys.path(FILE))?;
        if self.phase == Phase::Hidden {
            fs::write(sys.path(MARKER), "")?;
        }
        Ok(())
    }

    pub fn clear(sys: &dyn Sys) {
        let _ = fs::remove_file(sys.path(FILE));
        let _ = fs::remove_file(sys.path(MARKER));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let s = State {
            phase: Phase::Hidden,
            blocked_except: Some(vec!["/user.slice/a b.service".into()]),
            shielded: vec![(0o644, "/proc/asound/card1/codec#0".into())],
            gpu: Bdf::parse("0000:01:00.0").unwrap(),
            model: "NVIDIA GeForce GTX 1650".into(),
            bridge: Bdf::parse("0000:00:01.0"),
            had_drm: true,
            functions: vec![SavedFunction {
                bdf: Bdf::parse("0000:01:00.1").unwrap(),
                driver: None,
                power_control: Some("auto".into()),
                d3cold_allowed: Some("1".into()),
            }],
            announced: vec!["/sys/class/drm/card0/uevent".into()],
        };
        assert_eq!(State::from_text(&s.to_text()), Some(s));
    }

    #[test]
    fn rejects_damaged_files() {
        assert_eq!(State::from_text(""), None);
        assert_eq!(State::from_text("phase hidden\n"), None);
        assert_eq!(State::from_text("phase hidden\ngpu ../../etc\n"), None);
    }
}
