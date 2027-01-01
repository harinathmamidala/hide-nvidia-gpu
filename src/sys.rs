//! Everything that touches the running system goes through [`Sys`], so the
//! hide/restore logic can be tested against a simulated PCI bus.

use crate::bpf;
use crate::holders::{self, NodeSet, Scan, USERS};
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Result of an operation that may block inside the kernel.
#[derive(Debug)]
pub enum Isolated {
    Done,
    Failed(io::Error),
    /// Still blocked in the kernel when the timeout expired. It cannot be
    /// cancelled, and completes by itself once whatever it waits for is gone.
    TimedOut,
}

pub trait Sys {
    /// Prefix for all absolute paths: "/" on a real system.
    fn root(&self) -> &Path;
    fn write(&self, path: &str, value: &str) -> io::Result<()>;
    /// Like `write`, but survives the kernel blocking forever.
    fn write_isolated(&self, path: &str, value: &str, timeout: Duration) -> Isolated;
    /// Open a device node read-write and close it again.
    fn open_isolated(&self, path: &str, timeout: Duration) -> Isolated;
    /// Find processes that hold any of `nodes` open or mapped.
    fn scan_holders(&self, nodes: &NodeSet) -> io::Result<Scan>;
    /// See [`holders::compositor_cgroups`].
    fn compositor_cgroups(&self) -> Vec<String>;
    fn own_cgroup(&self) -> Option<String>;
    /// Deny `nodes` to every process of every user, except in some cgroups.
    fn block(&self, nodes: &NodeSet, except: &[String]) -> io::Result<()>;
    /// Ask the kernel whether `block` would work, without doing it.
    fn can_block(&self, nodes: &NodeSet, except: &[String]) -> io::Result<()>;
    fn unblock(&self) -> io::Result<()>;
    /// Whether the block is in place. Only root may ask; `None` is "don't know".
    fn block_attached(&self) -> Option<bool>;
    /// Whether the kernel denies this process one of `paths`. Opens nothing, so
    /// it does not wake the GPU.
    fn is_denied(&self, paths: &[String]) -> bool;
    /// Ask NVIDIA's own setuid tool to create a missing device node.
    fn create_nvidia_node(&self, minor: u32);
    fn sleep(&self, d: Duration);
    fn log(&self, message: &str);

    fn path(&self, path: &str) -> PathBuf {
        self.root().join(path.trim_start_matches('/'))
    }
    fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.path(path))
            .ok()
            .map(|s| s.trim().to_string())
    }
    fn exists(&self, path: &str) -> bool {
        self.path(path).exists()
    }
    /// Permission bits of a file or directory.
    fn mode(&self, path: &str) -> Option<u32> {
        Some(fs::metadata(self.path(path)).ok()?.permissions().mode() & 0o7777)
    }
    fn set_mode(&self, path: &str, mode: u32) -> io::Result<()> {
        fs::set_permissions(self.path(path), fs::Permissions::from_mode(mode))
    }
    /// Sorted names in a directory; empty if it does not exist.
    fn list(&self, path: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.path(path))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        names
    }
    /// Last component of a symlink's target, such as the name of a driver.
    fn link_name(&self, path: &str) -> Option<String> {
        let target = fs::read_link(self.path(path)).ok()?;
        Some(target.file_name()?.to_str()?.to_string())
    }
}

pub struct RealSys;

impl RealSys {
    pub fn syslog(&self, message: &str) {
        if let Ok(socket) = UnixDatagram::unbound() {
            // <30> is facility "daemon", severity "info".
            let line = format!("<30>hidedgpu[{}]: {message}", std::process::id());
            let _ = socket.send_to(line.as_bytes(), "/dev/log");
        }
    }

    /// Run `f` in a forked child and wait at most `timeout` for it.
    ///
    /// A sysfs write that removes a PCI device can block uninterruptibly. In a
    /// child, that cannot take this process down with it. The child inherits
    /// the operation lock, so no second operation starts while it is blocked.
    fn isolated(&self, timeout: Duration, f: impl FnOnce() -> io::Result<()>) -> Isolated {
        // SAFETY: the helper is single-threaded, so the child may use the heap.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Isolated::Failed(io::Error::last_os_error());
        }
        if pid == 0 {
            let code = match f() {
                Ok(()) => 0,
                Err(e) => e.raw_os_error().filter(|c| (1..255).contains(c)).unwrap_or(255),
            };
            // SAFETY: leaves the child at once, without running destructors.
            unsafe { libc::_exit(code) }
        }
        let deadline = Instant::now() + timeout;
        loop {
            let mut status = 0;
            // SAFETY: `pid` is our own child and `status` outlives the call.
            let r = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
            if r == pid {
                return if libc::WIFEXITED(status) {
                    match libc::WEXITSTATUS(status) {
                        0 => Isolated::Done,
                        255 => Isolated::Failed(io::Error::other("unknown error")),
                        code => Isolated::Failed(io::Error::from_raw_os_error(code)),
                    }
                } else {
                    Isolated::Failed(io::Error::other("the worker process was killed"))
                };
            }
            if r < 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Isolated::Failed(e);
                }
            }
            if Instant::now() >= deadline {
                return Isolated::TimedOut;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

/// Write with a single `write(2)` and never create the file: sysfs needs both.
fn write_existing(path: &Path, value: &str) -> io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .write_all(value.as_bytes())
}

const CGROUPS: &str = "/sys/fs/cgroup";

fn filter(nodes: &NodeSet, except: &[String]) -> io::Result<std::os::fd::OwnedFd> {
    let ids = except
        .iter()
        // On 64-bit systems, a cgroup's ID is the inode number of its directory.
        .map(|c| fs::metadata(format!("{CGROUPS}{c}")).map(|m| m.ino()))
        .collect::<io::Result<Vec<u64>>>()?;
    bpf::load(&bpf::program(nodes, &ids))
}

fn all_users() -> io::Result<fs::File> {
    fs::File::open(format!("{CGROUPS}{USERS}"))
}

impl Sys for RealSys {
    fn root(&self) -> &Path {
        Path::new("/")
    }
    fn write(&self, path: &str, value: &str) -> io::Result<()> {
        write_existing(&self.path(path), value)
    }
    fn write_isolated(&self, path: &str, value: &str, timeout: Duration) -> Isolated {
        let path = self.path(path);
        self.isolated(timeout, || write_existing(&path, value))
    }
    fn open_isolated(&self, path: &str, timeout: Duration) -> Isolated {
        let path = self.path(path);
        self.isolated(timeout, || {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map(drop)
        })
    }
    fn scan_holders(&self, nodes: &NodeSet) -> io::Result<Scan> {
        holders::scan(nodes)
    }
    fn compositor_cgroups(&self) -> Vec<String> {
        holders::compositor_cgroups()
    }
    fn own_cgroup(&self) -> Option<String> {
        holders::cgroup_of("self")
    }
    fn block(&self, nodes: &NodeSet, except: &[String]) -> io::Result<()> {
        bpf::attach(&all_users()?, &filter(nodes, except)?)
    }
    fn can_block(&self, nodes: &NodeSet, except: &[String]) -> io::Result<()> {
        bpf::attached(&all_users()?)?;
        filter(nodes, except).map(drop)
    }
    fn unblock(&self) -> io::Result<()> {
        bpf::detach(&all_users()?)
    }
    fn block_attached(&self) -> Option<bool> {
        bpf::attached(&all_users().ok()?).ok().map(|p| !p.is_empty())
    }
    fn is_denied(&self, paths: &[String]) -> bool {
        paths.iter().any(|p| {
            let Ok(path) = std::ffi::CString::new(self.path(p).as_os_str().as_bytes()) else {
                return false;
            };
            // SAFETY: `path` is a valid C string.
            let r = unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::W_OK) };
            // File permissions would give EACCES. EPERM comes from the filter.
            r != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        })
    }
    fn create_nvidia_node(&self, minor: u32) {
        for tool in ["/usr/bin/nvidia-modprobe", "/usr/sbin/nvidia-modprobe"] {
            if Path::new(tool).exists() {
                let _ = std::process::Command::new(tool)
                    .arg(format!("-c{minor}"))
                    .env_clear()
                    .status();
                return;
            }
        }
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
    /// To stderr for whoever started us, and to syslog/the journal.
    fn log(&self, message: &str) {
        // Not eprintln!, which panics if nobody is reading any more.
        let _ = writeln!(io::stderr(), "{message}");
        self.syslog(message);
    }
}
