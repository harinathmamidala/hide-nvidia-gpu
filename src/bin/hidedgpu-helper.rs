//! The privileged half. Takes a verb, fixed options and, at most, a PCI address.

use hidedgpu::pci::Bdf;
use hidedgpu::state;
use hidedgpu::sys::RealSys;
use hidedgpu::{ops, ops::Error};
use std::ffi::CString;
use std::io::Write;
use std::process::ExitCode;

const USAGE: &str = "usage: hidedgpu-helper check|hide [--remove] [--force] [PCI-ADDRESS] | restore";

/// Allow one operation at a time. The descriptor is left open on purpose, and
/// forked workers inherit it: one that is stuck in the kernel keeps the lock.
fn lock() -> Result<(), String> {
    std::fs::create_dir_all(state::DIR).map_err(|e| format!("Cannot create {}: {e}.", state::DIR))?;
    let path = CString::new(format!("{}/lock", state::DIR)).expect("no NUL in path");
    // SAFETY: `path` is a valid C string.
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600) };
    // SAFETY: `fd` is checked before it is used.
    if fd < 0 || unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = std::io::Error::last_os_error();
        return Err(if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            "Another hide or restore is still running. It may be waiting for a program to close the GPU: \
             see \"hidedgpu status\"."
                .into()
        } else {
            format!("Cannot lock {}/lock: {e}.", state::DIR)
        });
    }
    Ok(())
}

fn run(args: &[String]) -> Result<String, Error> {
    let sys = RealSys;
    let refused = |m: String| Error::Refused(vec![m]);
    let (verb, rest) = match args {
        [verb, rest @ ..] if matches!(verb.as_str(), "check" | "hide") => (verb.as_str(), rest),
        [verb] if verb == "restore" => ("restore", &[][..]),
        _ => return Err(refused(USAGE.into())),
    };
    let (mut remove, mut force, mut device) = (false, false, None);
    for a in rest {
        match a.as_str() {
            "--remove" => remove = true,
            "--force" => force = true,
            a if device.is_none() => {
                device = Some(Bdf::parse(a).ok_or_else(|| refused(format!("\"{a}\" is not a PCI address.")))?)
            }
            _ => return Err(refused(USAGE.into())),
        }
    }
    if remove && force {
        return Err(refused("A GPU that is in use cannot be removed, not even with --force.".into()));
    }
    let device = device.as_ref();
    // SAFETY: no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return Err(refused("This needs root. Use \"hidedgpu\", which asks for it.".into()));
    }
    // Do not inherit the caller's: the state must be readable, not writable.
    // SAFETY: no preconditions.
    unsafe { libc::umask(0o022) };
    lock().map_err(refused)?;
    if verb == "check" {
        return if remove { ops::check_removal(&sys, device) } else { ops::check_block(&sys, device) };
    }
    // Ctrl-C or a closed terminal must not stop us halfway.
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGPIPE] {
        // SAFETY: SIG_IGN is always a valid disposition.
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
    let result = match verb {
        "hide" if remove => ops::remove(&sys, device),
        "hide" => ops::block(&sys, device, force),
        _ => ops::restore(&sys),
    };
    match &result {
        Ok(m) => sys.syslog(m),
        Err(e) => sys.syslog(&format!("{verb} failed: {e}")),
    }
    result
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The result goes to stdout; progress and warnings go to stderr.
    let (message, code) = match run(&args) {
        Ok(message) => (message, ExitCode::SUCCESS),
        Err(e) => (e.to_string(), ExitCode::from(e.exit_code())),
    };
    let _ = writeln!(std::io::stdout(), "{message}");
    code
}
