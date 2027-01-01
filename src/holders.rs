//! Finding out who has the GPU open.
//!
//! This is the most important safety check. NVIDIA's driver does not refuse to
//! be removed while it is in use: it waits inside the kernel, without a
//! timeout, holding the lock that a later PCI rescan needs.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt};

/// How a device node behaves when its device goes away.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Users close these when udev announces that the device is gone.
    Announced,
    /// Users keep these until they exit.
    Pinned,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub major: u32,
    /// `None` matches every minor number.
    pub minor: Option<u32>,
    pub label: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, Default)]
pub struct NodeSet(pub Vec<Node>);

impl NodeSet {
    fn find(&self, major: u32, minor: u32) -> Option<&Node> {
        self.0
            .iter()
            .find(|n| n.major == major && n.minor.is_none_or(|m| m == minor))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub name: String,
    /// Such as `/user.slice/.../session.slice/plasma-kwin_wayland.service`.
    pub cgroup: String,
    pub nodes: BTreeSet<(Kind, String)>,
}

impl Holder {
    pub fn pinned(&self) -> bool {
        self.nodes.iter().any(|(k, _)| *k == Kind::Pinned)
    }
    /// A program the user started, rather than a part of the desktop or system.
    pub fn is_app(&self) -> bool {
        self.cgroup.starts_with(USERS)
            && !self.cgroup.contains(DESKTOP)
            && !COMPOSITORS.contains(&self.name.as_str())
    }
}

impl fmt::Display for Holder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let nodes: Vec<&str> = self.nodes.iter().map(|(_, n)| n.as_str()).collect();
        write!(f, "{} (pid {}): {}", self.name, self.pid, nodes.join(", "))
    }
}

/// The cgroup that holds everything that runs on behalf of users.
pub const USERS: &str = "/user.slice";
/// Where desktops run their own essential parts, as systemd recommends.
const DESKTOP: &str = "/session.slice/";
/// Process names, cut to 15 characters by the kernel.
const COMPOSITORS: [&str; 14] = [
    "kwin_wayland", "kwin_x11", "gnome-shell", "Xwayland", "Xorg", "sway", "Hyprland", "niri", "labwc",
    "wayfire", "river", "weston", "cosmic-comp", "cinnamon",
];

pub fn cgroup_of(pid: &str) -> Option<String> {
    let text = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    text.lines().find_map(|l| l.strip_prefix("0::")).map(str::to_string)
}

/// cgroups that belong to a compositor alone, and not to programs it started.
pub fn compositor_cgroups() -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|pid| pid.bytes().all(|b| b.is_ascii_digit()))
        .filter(|pid| {
            fs::read_to_string(format!("/proc/{pid}/comm"))
                .is_ok_and(|name| COMPOSITORS.contains(&name.trim()))
        })
        .filter_map(|pid| cgroup_of(&pid))
        .filter(|c| c.starts_with(USERS) && c.contains(DESKTOP) && c.ends_with(".service"))
        .collect();
    found.sort();
    found.dedup();
    found
}

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub holders: Vec<Holder>,
    /// Processes that could not be inspected. Not zero means "don't know".
    pub unreadable: usize,
}

/// Look through every process's open files and memory mappings. A mapping
/// keeps the device open even after its file descriptor was closed.
pub fn scan(nodes: &NodeSet) -> io::Result<Scan> {
    let mut result = Scan::default();
    for entry in fs::read_dir("/proc")?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        match scan_process(pid, nodes) {
            Ok(found) if found.is_empty() => {}
            Ok(found) => result.holders.push(Holder {
                pid,
                name: fs::read_to_string(format!("/proc/{pid}/comm"))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|_| "?".into()),
                cgroup: cgroup_of(&pid.to_string()).unwrap_or_default(),
                nodes: found,
            }),
            // ENOENT and ESRCH: the process exited while we were looking.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {}
            Err(_) => result.unreadable += 1,
        }
    }
    result.holders.sort_by_key(|h| h.pid);
    Ok(result)
}

fn scan_process(pid: u32, nodes: &NodeSet) -> io::Result<BTreeSet<(Kind, String)>> {
    let mut found = BTreeSet::new();
    for fd in fs::read_dir(format!("/proc/{pid}/fd"))? {
        // Follows the link to the open file itself, so this also works for
        // processes in containers and for nodes that were since deleted.
        let Ok(meta) = fs::metadata(fd?.path()) else {
            continue;
        };
        if !meta.file_type().is_char_device() {
            continue;
        }
        let (major, minor) = (libc::major(meta.rdev()), libc::minor(meta.rdev()));
        if let Some(node) = nodes.find(major, minor) {
            found.insert((node.kind, node.label.clone()));
        }
    }
    for line in fs::read_to_string(format!("/proc/{pid}/maps"))?.lines() {
        if let Some(hit) = match_mapping(line, nodes) {
            found.insert(hit);
        }
    }
    Ok(found)
}

/// `/proc/<pid>/maps` names the mapped file but not its device number.
fn match_mapping(line: &str, nodes: &NodeSet) -> Option<(Kind, String)> {
    let path = &line[line.find(" /dev/")? + 1..];
    let path = path.strip_suffix(" (deleted)").unwrap_or(path);
    nodes
        .0
        .iter()
        .find(|n| match n.label.strip_suffix('*') {
            Some(prefix) => path.starts_with(prefix),
            None => path == n.label,
        })
        .map(|n| (n.kind, n.label.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(major: u32, minor: Option<u32>, label: &str, kind: Kind) -> Node {
        Node { major, minor, label: label.into(), kind }
    }

    #[test]
    fn mappings_match_exact_names_and_prefixes() {
        let set = NodeSet(vec![
            node(195, None, "/dev/nvidia*", Kind::Pinned),
            node(226, Some(1), "/dev/dri/card1", Kind::Announced),
        ]);
        let hit = |l| match_mapping(l, &set).map(|(k, _)| k);
        assert_eq!(
            hit("7f00-7f01 rw-s 00000000 00:06 1034    /dev/nvidia0"),
            Some(Kind::Pinned)
        );
        assert_eq!(
            hit("7f00-7f01 rw-s 00000000 00:06 1034    /dev/dri/card1 (deleted)"),
            Some(Kind::Announced)
        );
        assert_eq!(hit("7f00-7f01 rw-s 00000000 00:06 1034    /dev/dri/card10"), None);
        assert_eq!(hit("7f00-7f01 r-xp 00000000 00:1c 99      /usr/lib/libc.so.6"), None);
    }

    #[test]
    fn tells_applications_from_the_desktop() {
        let user = "/user.slice/user-1000.slice/user@1000.service";
        let app = |name: &str, cgroup: String| {
            Holder { pid: 1, name: name.into(), cgroup, nodes: BTreeSet::new() }.is_app()
        };
        assert!(app("blender", format!("{user}/app.slice/app-blender.scope")));
        assert!(app("game", "/user.slice/user-1000.slice/session-2.scope".into()));
        assert!(!app("sway", "/user.slice/user-1000.slice/session-2.scope".into()));
        assert!(!app("plasmashell", format!("{user}/session.slice/plasma-plasmashell.service")));
        assert!(!app("systemd-logind", "/system.slice/systemd-logind.service".into()));
    }

    #[test]
    fn finds_an_open_node_in_this_process() {
        let _null = fs::File::open("/dev/null").unwrap();
        let set = NodeSet(vec![node(1, Some(3), "/dev/null", Kind::Pinned)]);
        let scan = scan(&set).unwrap();
        assert!(scan.holders.iter().any(|h| h.pid == std::process::id() && h.pinned()));
    }
}
